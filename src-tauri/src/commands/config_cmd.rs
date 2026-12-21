use std::sync::atomic::Ordering;
use std::time::{Duration, Instant};

use serde::Serialize;
use tauri::{AppHandle, Emitter, Manager, State};

use crate::cache::TranslationCacheState;
use crate::config::{
    load_from_path, normalize_config, save_to_path, AppConfig, ConfigState,
};
use crate::dictionary::{
    ensure_recommended_path_first, install_recommended_dictionary, recommended_mdx_path,
    DictionaryInstallState, DictionaryState, InstallRecommendedDictResult,
    RECOMMENDED_DICT_REL_PATH,
};
use crate::hotkey;
use crate::tray_state::TrayHotkeyToggle;
use tauri_plugin_autostart::ManagerExt;

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AppPaths {
    pub data_dir: String,
    pub config_path: String,
    pub log_dir: String,
    pub dicts_dir: String,
    pub recommended_dict_path: String,
    pub recommended_dict_relative: String,
    pub recommended_dict_present: bool,
}

#[tauri::command]
pub fn get_app_paths(state: State<'_, ConfigState>) -> AppPaths {
    let recommended = recommended_mdx_path(&state.paths.data_dir);
    let log_dir = state.paths.data_dir.join("logs");
    AppPaths {
        data_dir: state.paths.data_dir.to_string_lossy().into_owned(),
        config_path: state.paths.config_path.to_string_lossy().into_owned(),
        log_dir: log_dir.to_string_lossy().into_owned(),
        dicts_dir: state
            .paths
            .data_dir
            .join("dicts")
            .to_string_lossy()
            .into_owned(),
        recommended_dict_path: recommended.to_string_lossy().into_owned(),
        recommended_dict_relative: RECOMMENDED_DICT_REL_PATH.to_string(),
        recommended_dict_present: recommended.is_file(),
    }
}

#[tauri::command]
pub fn get_config(state: State<'_, ConfigState>) -> Result<AppConfig, String> {
    state
        .config
        .read()
        .map(|guard| guard.clone())
        .map_err(|_| "config lock poisoned".into())
}

/// One-shot notice describing startup config recovery, if any.
#[tauri::command]
pub fn take_startup_notice(state: State<'_, ConfigState>) -> Option<String> {
    state.startup_notice.lock().ok().and_then(|mut notice| notice.take())
}

#[tauri::command]
pub fn save_config(
    app: AppHandle,
    state: State<'_, ConfigState>,
    config: AppConfig,
) -> Result<AppConfig, String> {
    let next = normalize_config(config);
    hotkey::validate_hotkeys(&next)?;
    let _mutation = state
        .mutation
        .lock()
        .map_err(|_| "config lock poisoned".to_string())?;
    let previous = state
        .config
        .read()
        .map_err(|_| "config lock poisoned".to_string())?
        .clone();
    apply_and_commit(&app, &state, &previous, &next, true)?;
    clear_cache_on_engine_change(&app, &previous, &next);
    Ok(next)
}

/// Re-read `data/config.toml` into memory (after external edits).
#[tauri::command]
pub fn reload_config(app: AppHandle, state: State<'_, ConfigState>) -> Result<AppConfig, String> {
    let _mutation = state
        .mutation
        .lock()
        .map_err(|_| "config lock poisoned".to_string())?;
    // Read under the mutation lock so a concurrent save cannot change the file
    // between loading and committing.
    let loaded = load_from_path(&state.paths.config_path)?;
    let previous = state
        .config
        .read()
        .map_err(|_| "config lock poisoned".to_string())?
        .clone();
    apply_and_commit(&app, &state, &previous, &loaded, false)?;
    clear_cache_on_engine_change(&app, &previous, &loaded);
    let _ = app.emit("config-updated", &loaded);
    Ok(loaded)
}

/// Open the portable config file with the OS default editor.
#[tauri::command]
pub fn open_config_file(state: State<'_, ConfigState>) -> Result<(), String> {
    let path = &state.paths.config_path;
    if !path.exists() {
        let guard = state
            .config
            .read()
            .map_err(|_| "config lock poisoned".to_string())?;
        save_to_path(path, &guard)?;
    }
    open_path_with_default_app(path)
}

/// Open (and create if needed) the portable logs folder under `data/logs`.
#[tauri::command]
pub fn open_log_dir(state: State<'_, ConfigState>) -> Result<(), String> {
    let log_dir = state.paths.data_dir.join("logs");
    std::fs::create_dir_all(&log_dir).map_err(|e| format!("创建日志目录失败: {e}"))?;
    open_path_with_default_app(&log_dir)
}

/// Open the portable data directory in the file manager.
#[tauri::command]
pub fn open_data_dir(state: State<'_, ConfigState>) -> Result<(), String> {
    crate::config::ensure_data_dir(&state.paths)?;
    open_path_with_default_app(&state.paths.data_dir)
}

fn rollback_side_effects(app: &AppHandle, previous: &AppConfig) {
    let _ = sync_launch_at_startup(app, previous.general.launch_at_startup);
    let _ = hotkey::apply(app, previous);
    hotkey::emit_status(app);
}

fn sync_tray_hotkey_toggle(app: &AppHandle, enabled: bool) {
    if let Some(tray) = app.try_state::<TrayHotkeyToggle>() {
        let _ = tray.item.set_checked(enabled);
    }
}

fn invalidate_dictionary(app: &AppHandle) {
    if let Some(dict) = app.try_state::<DictionaryState>() {
        dict.invalidate();
    }
}

fn clear_cache_on_engine_change(app: &AppHandle, previous: &AppConfig, next: &AppConfig) {
    if previous.engine != next.engine {
        if let Some(cache) = app.try_state::<TranslationCacheState>() {
            cache.clear();
        }
    }
}

/// Apply OS side effects first, persist when requested, then commit memory.
/// Any failure restores the previous hotkeys/autostart registration.
fn apply_and_commit(
    app: &AppHandle,
    state: &State<'_, ConfigState>,
    previous: &AppConfig,
    next: &AppConfig,
    persist: bool,
) -> Result<(), String> {
    hotkey::apply(app, next)?;

    if let Err(err) = sync_launch_at_startup(app, next.general.launch_at_startup) {
        rollback_side_effects(app, previous);
        return Err(err);
    }

    if persist {
        if let Err(err) = save_to_path(&state.paths.config_path, next) {
            rollback_side_effects(app, previous);
            return Err(err);
        }
    }

    let commit = {
        state
            .config
            .write()
            .map_err(|_| "config lock poisoned".to_string())
            .map(|mut guard| *guard = next.clone())
    };
    if let Err(err) = commit {
        rollback_side_effects(app, previous);
        return Err(err);
    }

    sync_tray_hotkey_toggle(app, next.general.hotkey_enabled);
    invalidate_dictionary(app);
    hotkey::emit_status(app);
    Ok(())
}

/// Keep OS login-item registration in sync with `general.launch_at_startup`.
pub fn sync_launch_at_startup(app: &AppHandle, enabled: bool) -> Result<(), String> {
    let manager = app.autolaunch();
    let currently = manager
        .is_enabled()
        .map_err(|e| format!("读取开机自启状态失败: {e}"))?;
    if enabled == currently {
        return Ok(());
    }
    if enabled {
        manager
            .enable()
            .map_err(|e| format!("启用开机自启失败: {e}"))?;
    } else {
        manager
            .disable()
            .map_err(|e| format!("关闭开机自启失败: {e}"))?;
    }
    Ok(())
}

/// Open an http(s) URL with the OS default browser.
#[tauri::command]
pub fn open_url(url: String) -> Result<(), String> {
    let trimmed = url.trim();
    if !(trimmed.starts_with("https://") || trimmed.starts_with("http://")) {
        return Err("仅支持 http/https 链接".into());
    }
    open_url_with_default_browser(trimmed)
}

fn open_url_with_default_browser(url: &str) -> Result<(), String> {
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        // `cmd /C start "" <url>` opens the system default browser.
        std::process::Command::new("cmd")
            .args(["/C", "start", "", url])
            .creation_flags(CREATE_NO_WINDOW)
            .spawn()
            .map_err(|e| format!("打开浏览器失败: {e}"))?;
        return Ok(());
    }
    #[cfg(target_os = "macos")]
    {
        std::process::Command::new("open")
            .arg(url)
            .spawn()
            .map_err(|e| format!("打开浏览器失败: {e}"))?;
        return Ok(());
    }
    #[cfg(all(unix, not(target_os = "macos")))]
    {
        std::process::Command::new("xdg-open")
            .arg(url)
            .spawn()
            .map_err(|e| format!("打开浏览器失败: {e}"))?;
        return Ok(());
    }
    #[allow(unreachable_code)]
    Err("当前平台不支持打开链接".into())
}

fn open_path_with_default_app(path: &std::path::Path) -> Result<(), String> {
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        if path.is_dir() {
            std::process::Command::new("explorer")
                .arg(path)
                .creation_flags(CREATE_NO_WINDOW)
                .spawn()
                .map_err(|e| format!("打开目录失败: {e}"))?;
        } else {
            std::process::Command::new("cmd")
                .args(["/C", "start", "", &path.to_string_lossy()])
                .creation_flags(CREATE_NO_WINDOW)
                .spawn()
                .map_err(|e| format!("打开文件失败: {e}"))?;
        }
        return Ok(());
    }
    #[cfg(target_os = "macos")]
    {
        std::process::Command::new("open")
            .arg(path)
            .spawn()
            .map_err(|e| format!("打开文件失败: {e}"))?;
        return Ok(());
    }
    #[cfg(all(unix, not(target_os = "macos")))]
    {
        std::process::Command::new("xdg-open")
            .arg(path)
            .spawn()
            .map_err(|e| format!("打开文件失败: {e}"))?;
        return Ok(());
    }
    #[allow(unreachable_code)]
    Err("当前平台不支持打开该文件".into())
}

#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
struct DictInstallProgress {
    downloaded_bytes: u64,
    total_bytes: Option<u64>,
}

struct DictInstallGuard {
    app: AppHandle,
}

impl Drop for DictInstallGuard {
    fn drop(&mut self) {
        if let Some(state) = self.app.try_state::<DictionaryInstallState>() {
            state.finish();
        }
    }
}

/// Install the recommended dictionary into the portable data directory.
#[tauri::command]
pub async fn install_recommended_dict(
    app: AppHandle,
) -> Result<InstallRecommendedDictResult, String> {
    let install_state = app
        .try_state::<DictionaryInstallState>()
        .ok_or_else(|| "dictionary install state missing".to_string())?;
    if !install_state.begin() {
        return Err("推荐词典正在安装中".into());
    }
    let cancel = install_state.cancel_token();
    let _guard = DictInstallGuard { app: app.clone() };
    let (paths, follow_proxy) = {
        let state = app
            .try_state::<ConfigState>()
            .ok_or_else(|| "config state missing".to_string())?;
        let guard = state
            .config
            .read()
            .map_err(|_| "config lock poisoned".to_string())?;
        (state.paths.clone(), guard.general.follow_system_proxy)
    };

    let progress_app = app.clone();
    let mut last_emit: Option<Instant> = None;
    let outcome = install_recommended_dictionary(
        &paths,
        follow_proxy,
        move |downloaded, total| {
            let is_done = total.is_some_and(|total| downloaded >= total);
            let now = Instant::now();
            let should_emit = is_done
                || last_emit
                    .map(|last| now.duration_since(last) >= Duration::from_millis(120))
                    .unwrap_or(true);
            if !should_emit {
                return;
            }
            last_emit = Some(now);
            let _ = progress_app.emit(
                "dict-install-progress",
                DictInstallProgress {
                    downloaded_bytes: downloaded,
                    total_bytes: total,
                },
            );
        },
        move || cancel.load(Ordering::SeqCst),
    )
    .await?;

    let state = app
        .try_state::<ConfigState>()
        .ok_or_else(|| "config state missing".to_string())?;
    let _mutation = state
        .mutation
        .lock()
        .map_err(|_| "config lock poisoned".to_string())?;
    let saved = {
        let mut guard = state
            .config
            .write()
            .map_err(|_| "config lock poisoned".to_string())?;
        let mut updated = guard.clone();
        updated.dictionary.enabled = true;
        ensure_recommended_path_first(&mut updated);
        save_to_path(&state.paths.config_path, &updated)?;
        let saved = load_from_path(&state.paths.config_path)?;
        *guard = saved.clone();
        saved
    };
    invalidate_dictionary(&app);
    let _ = app.emit("config-updated", &saved);

    Ok(InstallRecommendedDictResult {
        status: outcome.status,
        relative_path: RECOMMENDED_DICT_REL_PATH.to_string(),
        absolute_path: outcome.absolute_path,
        config: saved,
    })
}

/// Request cancellation of an in-progress recommended dictionary download.
#[tauri::command]
pub fn cancel_install_recommended_dict(app: AppHandle) -> Result<(), String> {
    let state = app
        .try_state::<DictionaryInstallState>()
        .ok_or_else(|| "dictionary install state missing".to_string())?;
    state.request_cancel();
    Ok(())
}
