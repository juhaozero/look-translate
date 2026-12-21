use std::sync::Mutex;
use std::time::{Duration, Instant};

use arboard::Clipboard;
use enigo::{Enigo, Mouse, Settings};
use tauri::{
    AppHandle, Emitter, Manager, PhysicalPosition, PhysicalSize, Position, Size, WebviewWindow,
};

/// Tracks when the popup was last shown to ignore spurious early blur events.
#[derive(Default)]
pub struct PopupUiState {
    pub last_shown: Mutex<Option<Instant>>,
    pub input_mode: Mutex<bool>,
}

/// Pending settings sidebar target (e.g. `service`) set before showing the window.
#[derive(Default)]
pub struct SettingsUiState {
    pub pending_nav: Mutex<Option<String>>,
}

#[tauri::command]
pub fn get_popup_input_mode(app: AppHandle) -> bool {
    app.state::<PopupUiState>()
        .input_mode
        .lock()
        .map(|v| *v)
        .unwrap_or(false)
}

pub fn open_input_popup(app: &AppHandle) -> Result<(), String> {
    let translations = app.state::<crate::translate::TranslationState>();
    translations.begin();
    translations.clear();
    *app.state::<PopupUiState>()
        .input_mode
        .lock()
        .map_err(|e| e.to_string())? = true;
    open_popup(app)?;
    app.emit("input-translation-opened", ())
        .map_err(|e| e.to_string())
}

fn show_window(window: &WebviewWindow) -> Result<(), String> {
    // `show` only flips visibility and `set_focus` skips minimized windows.
    let _ = window.unminimize();
    window.show().map_err(|e| e.to_string())?;
    window.set_focus().map_err(|e| e.to_string())?;
    Ok(())
}

pub fn open_settings(app: &AppHandle) -> Result<(), String> {
    open_settings_at(app, None)
}

pub fn open_settings_at(app: &AppHandle, nav: Option<&str>) -> Result<(), String> {
    if let Some(nav) = nav.map(str::trim).filter(|s| !s.is_empty()) {
        if let Some(state) = app.try_state::<SettingsUiState>() {
            if let Ok(mut guard) = state.pending_nav.lock() {
                *guard = Some(nav.to_string());
            }
        }
        let _ = app.emit("settings-navigate", nav);
    }

    let window = app
        .get_webview_window("settings")
        .ok_or_else(|| "settings window not found".to_string())?;
    show_window(&window)
}

pub fn open_onboarding(app: &AppHandle) -> Result<(), String> {
    let window = app
        .get_webview_window("onboarding")
        .ok_or_else(|| "onboarding window not found".to_string())?;
    let _ = window.center();
    show_window(&window)?;
    let _ = app.emit("onboarding-opened", ());
    Ok(())
}

pub fn hide_onboarding(app: &AppHandle) -> Result<(), String> {
    let window = app
        .get_webview_window("onboarding")
        .ok_or_else(|| "onboarding window not found".to_string())?;
    window.hide().map_err(|e| e.to_string())
}

/// Mark first-run welcome dismissed, persist, and hide the window.
pub fn complete_onboarding(app: &AppHandle) -> Result<(), String> {
    use crate::config::{save_to_path, ConfigState};

    let state = app.state::<ConfigState>();
    let updated = {
        let _mutation = state
            .mutation
            .lock()
            .map_err(|_| "config lock poisoned".to_string())?;
        let mut guard = state
            .config
            .write()
            .map_err(|_| "config lock poisoned".to_string())?;
        if !guard.general.onboarding_done {
            guard.general.onboarding_done = true;
            save_to_path(&state.paths.config_path, &guard)?;
            Some(guard.clone())
        } else {
            None
        }
    };
    if let Some(config) = updated {
        let _ = app.emit("config-updated", &config);
    }
    hide_onboarding(app)
}

pub fn open_popup(app: &AppHandle) -> Result<(), String> {
    let window = app
        .get_webview_window("popup")
        .ok_or_else(|| "popup window not found".to_string())?;

    if let Err(err) = position_near_cursor(app, &window) {
        eprintln!("[look-translate] position popup failed: {err}");
    }

    if let Some(state) = app.try_state::<PopupUiState>() {
        if let Ok(mut guard) = state.last_shown.lock() {
            *guard = Some(Instant::now());
        }
    }

    show_window(&window)
}

pub fn hide_popup(app: &AppHandle) -> Result<(), String> {
    let window = app
        .get_webview_window("popup")
        .ok_or_else(|| "popup window not found".to_string())?;
    window.hide().map_err(|e| e.to_string())
}

/// Snapshot the cursor monitor, then cover it with the OCR region picker.
pub fn open_ocr_select(app: &AppHandle) -> Result<(), String> {
    use crate::ocr::{begin_ocr_session, OcrSessionState};

    let window = app
        .get_webview_window("ocr-select")
        .ok_or_else(|| "ocr-select window not found".to_string())?;

    let (cx, cy) = cursor_position()?;
    let (x, y, width, height) = monitor_bounds_for_point(app, cx, cy)?;

    // Capture BEFORE showing the overlay so OCR never reads the dim mask.
    let session = begin_ocr_session(x, y, width, height)?;
    if let Some(state) = app.try_state::<OcrSessionState>() {
        state.store(session);
    } else {
        return Err("OCR 会话状态未初始化".into());
    }

    window
        .set_size(Size::Physical(PhysicalSize { width, height }))
        .map_err(|e| e.to_string())?;
    window
        .set_position(Position::Physical(PhysicalPosition { x, y }))
        .map_err(|e| e.to_string())?;
    window.set_always_on_top(true).map_err(|e| e.to_string())?;
    show_window(&window)?;
    let _ = app.emit("ocr-select-opened", ());
    Ok(())
}

pub fn hide_ocr_select(app: &AppHandle) -> Result<(), String> {
    let window = app
        .get_webview_window("ocr-select")
        .ok_or_else(|| "ocr-select window not found".to_string())?;
    window.hide().map_err(|e| e.to_string())
}

fn monitor_bounds_for_point(
    app: &AppHandle,
    cx: i32,
    cy: i32,
) -> Result<(i32, i32, u32, u32), String> {
    let monitors = app.available_monitors().map_err(|e| e.to_string())?;
    let monitor = monitors
        .into_iter()
        .find(|m| {
            let pos = m.position();
            let size = m.size();
            cx >= pos.x
                && cy >= pos.y
                && cx < pos.x + size.width as i32
                && cy < pos.y + size.height as i32
        })
        .or_else(|| app.primary_monitor().ok().flatten())
        .ok_or_else(|| "未找到可用显示器".to_string())?;

    let pos = monitor.position();
    let size = monitor.size();
    Ok((pos.x, pos.y, size.width, size.height))
}

/// Hide popup on blur, unless it was just shown (avoids flicker on open).
pub fn maybe_hide_popup_on_blur(app: &AppHandle) {
    if let Some(state) = app.try_state::<PopupUiState>() {
        if let Ok(guard) = state.last_shown.lock() {
            if let Some(shown_at) = *guard {
                if shown_at.elapsed() < Duration::from_millis(250) {
                    return;
                }
            }
        }
    }
    let _ = hide_popup(app);
}

fn cursor_position() -> Result<(i32, i32), String> {
    let enigo = Enigo::new(&Settings::default()).map_err(|e| format!("enigo: {e}"))?;
    enigo
        .location()
        .map_err(|e| format!("read cursor position: {e}"))
}

fn position_near_cursor(app: &AppHandle, window: &WebviewWindow) -> Result<(), String> {
    let (cx, cy) = cursor_position()?;
    let outer = window.outer_size().map_err(|e| e.to_string())?;
    let width = outer.width as i32;
    let height = outer.height as i32;

    let mut x = cx + 12;
    let mut y = cy + 18;

    if let Ok(monitors) = app.available_monitors() {
        if let Some(monitor) = monitors.into_iter().find(|m| {
            let pos = m.position();
            let size = m.size();
            cx >= pos.x
                && cy >= pos.y
                && cx < pos.x + size.width as i32
                && cy < pos.y + size.height as i32
        }) {
            let pos = monitor.position();
            let size = monitor.size();
            let left = pos.x;
            let top = pos.y;
            let right = pos.x + size.width as i32;
            let bottom = pos.y + size.height as i32;
            x = x.clamp(left, (right - width).max(left));
            y = y.clamp(top, (bottom - height).max(top));
        }
    }

    window
        .set_position(Position::Physical(PhysicalPosition { x, y }))
        .map_err(|e| e.to_string())
}

#[tauri::command]
pub fn show_settings_window(app: AppHandle, nav: Option<String>) -> Result<(), String> {
    open_settings_at(&app, nav.as_deref())
}

/// Consume a pending settings nav target (set by `show_settings_window`).
#[tauri::command]
pub fn take_settings_nav(app: AppHandle) -> Option<String> {
    let state = app.try_state::<SettingsUiState>()?;
    let mut guard = state.pending_nav.lock().ok()?;
    guard.take()
}

#[tauri::command]
pub fn show_onboarding_window(app: AppHandle) -> Result<(), String> {
    open_onboarding(&app)
}

#[tauri::command]
pub fn complete_onboarding_window(app: AppHandle) -> Result<(), String> {
    complete_onboarding(&app)
}

#[tauri::command]
pub fn show_popup_window(app: AppHandle) -> Result<(), String> {
    open_popup(&app)
}

#[tauri::command]
pub fn hide_popup_window(app: AppHandle) -> Result<(), String> {
    hide_popup(&app)
}

#[tauri::command]
pub fn copy_text(text: String) -> Result<(), String> {
    let mut clipboard = Clipboard::new().map_err(|e| format!("打开剪贴板失败: {e}"))?;
    clipboard
        .set_text(text)
        .map_err(|e| format!("复制失败: {e}"))
}
