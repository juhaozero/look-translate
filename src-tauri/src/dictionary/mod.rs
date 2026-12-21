//! Offline dictionary providers (MDict in MVP).

mod html;
mod install;
mod mdict;
mod short_word;

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use serde::Serialize;

use crate::config::AppConfig;

pub use install::{
    ensure_recommended_path_first, install_recommended_dictionary, recommended_mdx_path,
    DictionaryInstallState, InstallRecommendedDictResult, RECOMMENDED_DICT_REL_PATH,
};
pub use short_word::is_short_word;

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DictEntry {
    pub text: String,
    pub source: String,
    pub path: String,
}

pub trait DictionaryProvider: Send + Sync {
    fn lookup(&self, word: &str) -> Result<Option<DictEntry>, String>;
}

/// Resolve config path to an `.mdx` file (file path or directory containing .mdx).
/// Relative paths are resolved against `data_dir` when provided.
pub fn resolve_mdx_path(raw: &str, data_dir: Option<&Path>) -> Result<PathBuf, String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err("词典路径为空".into());
    }
    let path = PathBuf::from(trimmed);
    let path = if path.is_absolute() {
        path
    } else if let Some(base) = data_dir {
        base.join(path)
    } else {
        path
    };

    if !path.exists() {
        return Err(format!("词典路径不存在: {}", path.display()));
    }
    if path.is_file() {
        if path
            .extension()
            .and_then(|e| e.to_str())
            .is_some_and(|e| e.eq_ignore_ascii_case("mdx"))
        {
            return Ok(path);
        }
        return Err(format!("不是 .mdx 文件: {}", path.display()));
    }
    if path.is_dir() {
        let mut files: Vec<PathBuf> = std::fs::read_dir(&path)
            .map_err(|e| format!("读取词典目录失败: {e}"))?
            .filter_map(|entry| entry.ok().map(|e| e.path()))
            .filter(|p| {
                p.extension()
                    .and_then(|e| e.to_str())
                    .is_some_and(|e| e.eq_ignore_ascii_case("mdx"))
            })
            .collect();
        files.sort();
        return files.into_iter().next().ok_or_else(|| {
            format!("目录中未找到 .mdx 文件: {}", path.display())
        });
    }
    Err(format!("无效的词典路径: {}", path.display()))
}

pub fn display_name(path: &Path) -> String {
    path.file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("dictionary")
        .to_string()
}

/// Keeps configured MDX files open for repeated lookups.
pub struct DictionaryState {
    open: Mutex<HashMap<PathBuf, mdict::MdictProvider>>,
}

impl Default for DictionaryState {
    fn default() -> Self {
        Self {
            open: Mutex::new(HashMap::new()),
        }
    }
}

impl DictionaryState {
    pub fn invalidate(&self) {
        if let Ok(mut guard) = self.open.lock() {
            guard.clear();
        }
    }

    /// Query configured dictionaries in priority order, falling back when a
    /// path is missing/unreadable or an entry is not found.
    pub fn lookup_for_config(
        &self,
        config: &AppConfig,
        data_dir: &Path,
        word: &str,
    ) -> Result<Option<DictEntry>, String> {
        if !config.dictionary.enabled {
            return Ok(None);
        }
        if !is_short_word(word) {
            return Ok(None);
        }
        if config.dictionary.paths.iter().all(|p| p.trim().is_empty()) {
            return Ok(None);
        }

        let mut guard = self
            .open
            .lock()
            .map_err(|_| "dictionary lock poisoned".to_string())?;
        let mut seen = HashSet::new();
        let mut queried_any = false;
        let mut last_error: Option<String> = None;

        for raw_path in &config.dictionary.paths {
            let trimmed = raw_path.trim();
            if trimmed.is_empty() {
                continue;
            }
            let mdx_path = match resolve_mdx_path(trimmed, Some(data_dir)) {
                Ok(path) => path,
                Err(err) => {
                    last_error = Some(err);
                    continue;
                }
            };
            if !seen.insert(mdx_path.clone()) {
                continue;
            }

            if !guard.contains_key(&mdx_path) {
                match mdict::MdictProvider::open(&mdx_path) {
                    Ok(provider) => {
                        guard.insert(mdx_path.clone(), provider);
                    }
                    Err(err) => {
                        last_error = Some(err);
                        continue;
                    }
                }
            }

            let lookup = match guard.get(&mdx_path) {
                Some(provider) => provider.lookup(word),
                None => continue,
            };
            match lookup {
                Ok(Some(entry)) => return Ok(Some(entry)),
                Ok(None) => queried_any = true,
                Err(err) => last_error = Some(err),
            }
        }

        if let Some(err) = last_error {
            if queried_any {
                eprintln!("[look-translate] dictionary lookup warning: {err}");
                Ok(None)
            } else {
                Err(err)
            }
        } else {
            Ok(None)
        }
    }
}

/// Sync helper for translate pipeline (may open MDX on first use).
pub fn lookup_short_word(
    state: &DictionaryState,
    config: &AppConfig,
    data_dir: &Path,
    word: &str,
) -> Option<DictEntry> {
    match state.lookup_for_config(config, data_dir, word) {
        Ok(entry) => entry,
        Err(err) => {
            eprintln!("[look-translate] dictionary lookup failed: {err}");
            None
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use std::time::{SystemTime, UNIX_EPOCH};

    #[test]
    fn resolve_rejects_missing() {
        assert!(resolve_mdx_path("C:/definitely-missing-dict-xyz.mdx", None).is_err());
    }

    #[test]
    fn resolve_directory_picks_mdx() {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let dir = std::env::temp_dir().join(format!("look-translate-dict-{nanos}"));
        fs::create_dir_all(&dir).unwrap();
        let mdx = dir.join("demo.mdx");
        fs::write(&mdx, b"not-a-real-mdx").unwrap();
        let resolved = resolve_mdx_path(dir.to_str().unwrap(), None).unwrap();
        assert_eq!(resolved, mdx);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn lookup_blank_and_invalid_paths() {
        let state = DictionaryState::default();
        let mut config = AppConfig::default();
        config.dictionary.paths = vec!["   ".into()];
        let blank = state
            .lookup_for_config(&config, Path::new("."), "hello")
            .unwrap();
        assert!(blank.is_none());

        config.dictionary.paths =
            vec!["C:/definitely-missing-dict-xyz-one.mdx".into()];
        assert!(state
            .lookup_for_config(&config, Path::new("."), "hello")
            .is_err());
    }

    #[test]
    fn resolve_relative_against_data_dir() {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let data_dir = std::env::temp_dir().join(format!("look-translate-data-{nanos}"));
        let dicts = data_dir.join("dicts");
        fs::create_dir_all(&dicts).unwrap();
        let mdx = dicts.join("ecdict.mdx");
        fs::write(&mdx, b"not-a-real-mdx").unwrap();
        let resolved = resolve_mdx_path("dicts/ecdict.mdx", Some(&data_dir)).unwrap();
        assert_eq!(resolved, mdx);
        let _ = fs::remove_dir_all(&data_dir);
    }
}
