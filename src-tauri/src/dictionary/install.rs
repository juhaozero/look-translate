//! Download and install the recommended ECDICT MDX dictionary into `data/dicts/`.

use std::fs::{self, File};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

use futures::StreamExt;
use serde::Serialize;

use crate::config::{AppConfig, ConfigPaths};

/// Relative path stored in `dictionary.paths` (resolved against `data/`).
pub const RECOMMENDED_DICT_REL_PATH: &str = "dicts/ecdict.mdx";
pub const DICTS_DIR_NAME: &str = "dicts";
pub const RECOMMENDED_MDX_FILE: &str = "ecdict.mdx";

const DOWNLOAD_URL: &str =
    "https://github.com/skywind3000/ECDICT/releases/download/1.0.28/ecdict-mdx-headless-28.zip";
const DOWNLOAD_FILE_NAME: &str = "ecdict-mdx-headless-28.zip";
const DOWNLOAD_TIMEOUT_SECS: u64 = 600;

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct InstallRecommendedDictResult {
    /// `already_present` | `installed`
    pub status: String,
    pub relative_path: String,
    pub absolute_path: String,
    pub config: AppConfig,
}

pub fn recommended_mdx_path(data_dir: &Path) -> PathBuf {
    data_dir.join(DICTS_DIR_NAME).join(RECOMMENDED_MDX_FILE)
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct InstallRecommendedDictOutcome {
    pub status: String,
    pub absolute_path: String,
}

/// Shared state for the one-at-a-time recommended dictionary install task.
#[derive(Default)]
pub struct DictionaryInstallState {
    installing: AtomicBool,
    cancel: Arc<AtomicBool>,
}

impl DictionaryInstallState {
    pub fn begin(&self) -> bool {
        if self.installing.swap(true, Ordering::SeqCst) {
            return false;
        }
        self.cancel.store(false, Ordering::SeqCst);
        true
    }

    pub fn finish(&self) {
        self.installing.store(false, Ordering::SeqCst);
    }

    pub fn request_cancel(&self) {
        self.cancel.store(true, Ordering::SeqCst);
    }

    pub fn cancel_token(&self) -> Arc<AtomicBool> {
        self.cancel.clone()
    }
}

/// Download/extract the recommended dictionary files only.
/// Config merging is done by the caller under the config mutation lock so
/// concurrent settings edits made during the download are not overwritten.
pub async fn install_recommended_dictionary<F, C>(
    paths: &ConfigPaths,
    follow_system_proxy: bool,
    mut on_progress: F,
    is_cancelled: C,
) -> Result<InstallRecommendedDictOutcome, String>
where
    F: FnMut(u64, Option<u64>),
    C: Fn() -> bool,
{
    crate::config::ensure_data_dir(paths)?;
    let dest = recommended_mdx_path(&paths.data_dir);
    let absolute_path = dest.to_string_lossy().into_owned();

    let status = if dest.is_file() {
        "already_present".to_string()
    } else {
        download_and_extract(
            paths,
            follow_system_proxy,
            &dest,
            &mut on_progress,
            &is_cancelled,
        )
        .await?;
        if !dest.is_file() {
            return Err("安装后未找到词典文件".into());
        }
        "installed".to_string()
    };

    Ok(InstallRecommendedDictOutcome {
        status,
        absolute_path,
    })
}

pub fn ensure_recommended_path_first(config: &mut AppConfig) {
    let recommended = RECOMMENDED_DICT_REL_PATH.to_string();
    config
        .dictionary
        .paths
        .retain(|p| p.trim() != recommended && !p.trim().is_empty());
    config.dictionary.paths.insert(0, recommended);
}

async fn download_and_extract<F, C>(
    paths: &ConfigPaths,
    follow_system_proxy: bool,
    dest_mdx: &Path,
    on_progress: &mut F,
    is_cancelled: &C,
) -> Result<(), String>
where
    F: FnMut(u64, Option<u64>),
    C: Fn() -> bool,
{
    let tmp_dir = paths.data_dir.join(DICTS_DIR_NAME).join(".tmp");
    fs::create_dir_all(&tmp_dir)
        .map_err(|e| format!("创建临时目录失败: {e}"))?;
    let zip_path = tmp_dir.join(DOWNLOAD_FILE_NAME);

    let cleanup = |zip_path: &Path, tmp_dir: &Path| {
        let _ = fs::remove_file(zip_path);
        let _ = fs::remove_dir_all(tmp_dir);
    };

    if let Err(err) = download_zip(
        &zip_path,
        follow_system_proxy,
        on_progress,
        is_cancelled,
    )
    .await
    {
        cleanup(&zip_path, &tmp_dir);
        return Err(err);
    }

    if is_cancelled() {
        cleanup(&zip_path, &tmp_dir);
        return Err("已取消下载".into());
    }

    if let Err(err) = extract_first_mdx(&zip_path, dest_mdx) {
        cleanup(&zip_path, &tmp_dir);
        let _ = fs::remove_file(dest_mdx);
        return Err(err);
    }

    cleanup(&zip_path, &tmp_dir);
    Ok(())
}

async fn download_zip<F, C>(
    zip_path: &Path,
    follow_system_proxy: bool,
    on_progress: &mut F,
    is_cancelled: &C,
) -> Result<(), String>
where
    F: FnMut(u64, Option<u64>),
    C: Fn() -> bool,
{
    let mut builder = reqwest::Client::builder()
        .timeout(std::time::Duration::from_secs(DOWNLOAD_TIMEOUT_SECS))
        .user_agent(concat!("look-translate/", env!("CARGO_PKG_VERSION")));
    if !follow_system_proxy {
        builder = builder.no_proxy();
    }
    let client = builder
        .build()
        .map_err(|e| format!("创建 HTTP 客户端失败: {e}"))?;

    if is_cancelled() {
        return Err("已取消下载".into());
    }
    let response = client
        .get(DOWNLOAD_URL)
        .send()
        .await
        .map_err(|e| format!("下载词典失败: {e}"))?;
    if !response.status().is_success() {
        return Err(format!(
            "下载词典失败: HTTP {}",
            response.status().as_u16()
        ));
    }
    let total = response.content_length();

    if let Some(parent) = zip_path.parent() {
        fs::create_dir_all(parent).map_err(|e| format!("创建下载目录失败: {e}"))?;
    }
    let mut file =
        File::create(zip_path).map_err(|e| format!("写入下载文件失败: {e}"))?;
    let mut downloaded: u64 = 0;
    let mut stream = response.bytes_stream();
    while let Some(chunk) = stream.next().await {
        if is_cancelled() {
            return Err("已取消下载".into());
        }
        let chunk = chunk.map_err(|e| format!("读取下载内容失败: {e}"))?;
        file.write_all(&chunk)
            .map_err(|e| format!("写入下载文件失败: {e}"))?;
        downloaded = downloaded.saturating_add(chunk.len() as u64);
        on_progress(downloaded, total);
    }
    file.flush()
        .map_err(|e| format!("写入下载文件失败: {e}"))?;
    if downloaded < 1024 {
        return Err("下载内容过小，可能不是有效的词典压缩包".into());
    }
    Ok(())
}

fn extract_first_mdx(zip_path: &Path, dest_mdx: &Path) -> Result<(), String> {
    let file = File::open(zip_path).map_err(|e| format!("打开压缩包失败: {e}"))?;
    let mut archive =
        zip::ZipArchive::new(file).map_err(|e| format!("解析压缩包失败: {e}"))?;

    let mut mdx_index = None;
    for i in 0..archive.len() {
        let entry = archive
            .by_index(i)
            .map_err(|e| format!("读取压缩包条目失败: {e}"))?;
        if entry.is_dir() {
            continue;
        }
        let name = entry.name().replace('\\', "/");
        let file_name = name.rsplit('/').next().unwrap_or(name.as_str());
        if file_name.to_ascii_lowercase().ends_with(".mdx") {
            mdx_index = Some(i);
            break;
        }
    }

    let index = mdx_index.ok_or_else(|| "压缩包中未找到 .mdx 文件".to_string())?;
    let mut entry = archive
        .by_index(index)
        .map_err(|e| format!("读取 .mdx 条目失败: {e}"))?;

    if let Some(parent) = dest_mdx.parent() {
        fs::create_dir_all(parent).map_err(|e| format!("创建词典目录失败: {e}"))?;
    }
    // Write via temp then rename so a failed extract does not leave a half file.
    let tmp_out = dest_mdx.with_extension("mdx.partial");
    {
        let mut out =
            File::create(&tmp_out).map_err(|e| format!("创建词典文件失败: {e}"))?;
        io::copy(&mut entry, &mut out).map_err(|e| format!("解压词典失败: {e}"))?;
        out.flush().map_err(|e| format!("写入词典失败: {e}"))?;
    }
    if dest_mdx.exists() {
        fs::remove_file(dest_mdx).map_err(|e| format!("替换旧词典失败: {e}"))?;
    }
    fs::rename(&tmp_out, dest_mdx).map_err(|e| format!("完成词典安装失败: {e}"))?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ensure_path_goes_first() {
        let mut config = AppConfig::default();
        config.dictionary.paths = vec!["D:/other.mdx".into(), RECOMMENDED_DICT_REL_PATH.into()];
        ensure_recommended_path_first(&mut config);
        assert_eq!(
            config.dictionary.paths,
            vec![RECOMMENDED_DICT_REL_PATH.to_string(), "D:/other.mdx".into()]
        );
    }

    #[test]
    fn install_state_prevents_concurrent_and_resets_cancel() {
        let state = DictionaryInstallState::default();
        assert!(state.begin());
        assert!(!state.begin());
        let token = state.cancel_token();
        assert!(!token.load(Ordering::SeqCst));
        state.request_cancel();
        assert!(token.load(Ordering::SeqCst));
        state.finish();
        assert!(state.begin());
        assert!(!token.load(Ordering::SeqCst));
        state.finish();
    }
}
