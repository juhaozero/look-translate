use tauri::{AppHandle, Emitter, Manager};

use crate::config::{save_to_path, ConfigState};
use crate::hotkey::{self, HotkeyStatus};
use crate::tray_state::TrayHotkeyToggle;

#[tauri::command]
pub fn get_hotkey_status(app: AppHandle) -> Result<HotkeyStatus, String> {
    hotkey::status(&app)
}

/// Toggle hotkey from tray; persists config and re-registers shortcuts.
pub fn toggle_hotkey_enabled(app: &AppHandle) -> Result<bool, String> {
    let state = app.state::<ConfigState>();
    let _mutation = state
        .mutation
        .lock()
        .map_err(|_| "config lock poisoned".to_string())?;
    let previous = state
        .config
        .read()
        .map_err(|_| "config lock poisoned".to_string())?
        .clone();
    let mut snapshot = previous.clone();
    snapshot.general.hotkey_enabled = !previous.general.hotkey_enabled;

    hotkey::apply(app, &snapshot)?;

    if let Err(err) = save_to_path(&state.paths.config_path, &snapshot) {
        let _ = hotkey::apply(app, &previous);
        hotkey::emit_status(app);
        return Err(err);
    }

    let commit = state
        .config
        .write()
        .map_err(|_| "config lock poisoned".to_string())
        .map(|mut config| *config = snapshot.clone());
    if let Err(err) = commit {
        let _ = hotkey::apply(app, &previous);
        hotkey::emit_status(app);
        return Err(err);
    }

    if let Some(tray) = app.try_state::<TrayHotkeyToggle>() {
        let _ = tray.item.set_checked(snapshot.general.hotkey_enabled);
    }
    hotkey::emit_status(app);
    let _ = app.emit("config-updated", &snapshot);

    Ok(snapshot.general.hotkey_enabled)
}
