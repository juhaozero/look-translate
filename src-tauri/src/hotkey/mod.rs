//! Global hotkey registration.
//!
//! - Translate hotkey → clipboard selection capture
//! - OCR hotkey → screenshot OCR (separate path, never a clipboard fallback)

use std::str::FromStr;
use std::sync::mpsc::{self, SyncSender, TrySendError};
use std::sync::Mutex;

use serde::Serialize;
use tauri::{AppHandle, Emitter, Manager};
use tauri_plugin_global_shortcut::{GlobalShortcutExt, Shortcut, ShortcutEvent, ShortcutState};

use crate::commands::{capture_cmd, window_cmd};
use crate::config::{AppConfig, ConfigState};

#[allow(dead_code)]
pub const DEFAULT_TRANSLATE_HOTKEY: &str = "Ctrl+Shift+D";
#[allow(dead_code)]
pub const DEFAULT_OCR_HOTKEY: &str = "Ctrl+Shift+S";

type HotkeyAction = fn(&AppHandle);

pub struct HotkeyDispatcher(SyncSender<HotkeyAction>);

impl HotkeyDispatcher {
    pub fn start(app: &AppHandle) -> std::io::Result<Self> {
        // Keep one pending action during a burst, without building a backlog of
        // clipboard captures that could run after the user has switched apps.
        let (sender, receiver) = mpsc::sync_channel::<HotkeyAction>(1);
        let app = app.clone();
        std::thread::Builder::new()
            .name("hotkey-dispatch".into())
            .spawn(move || {
                while let Ok(action) = receiver.recv() {
                    action(&app);
                }
            })?;
        Ok(Self(sender))
    }

    fn dispatch(&self, action: HotkeyAction) {
        // The plugin holds its shortcut mutex throughout this callback. Window
        // calls can wait for the main thread, which also needs that mutex.
        if let Err(TrySendError::Disconnected(_)) = self.0.try_send(action) {
            eprintln!("[look-translate] hotkey dispatcher stopped");
        }
    }
}

fn on_release(action: HotkeyAction) -> impl Fn(&AppHandle, &Shortcut, ShortcutEvent) {
    move |app, _shortcut, event| {
        // Allow the shortcut key to be released before simulating Ctrl+C.
        if event.state == ShortcutState::Released {
            app.state::<HotkeyDispatcher>().dispatch(action);
        }
    }
}

fn show_input_popup(app: &AppHandle) {
    if let Err(err) = window_cmd::open_input_popup(app) {
        eprintln!("[look-translate] open input popup failed: {err}");
    }
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct HotkeyStatus {
    pub enabled: bool,
    pub translate: String,
    pub ocr: String,
    pub input: String,
    pub translate_registered: bool,
    pub ocr_registered: bool,
    pub input_registered: bool,
    /// Backward-compatible alias of `translate_registered`.
    pub registered: bool,
}

/// Validate a hotkey string such as `Ctrl+Shift+D`.
pub fn validate_shortcut(raw: &str) -> Result<Shortcut, String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err("热键不能为空".into());
    }
    let shortcut = Shortcut::from_str(trimmed).map_err(|e| format!("无效热键 `{trimmed}`: {e}"))?;
    if shortcut.mods.is_empty() {
        return Err(format!(
            "无效热键 `{trimmed}`: 需包含 Ctrl / Alt / Shift / Super 中的至少一个修饰键"
        ));
    }
    Ok(shortcut)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum BindingKind {
    Translate,
    Ocr,
    Input,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
struct HotkeyBindings {
    translate: Option<Shortcut>,
    ocr: Option<Shortcut>,
    input: Option<Shortcut>,
}

impl HotkeyBindings {
    fn from_config(config: &AppConfig) -> Result<Self, String> {
        let (translate, ocr, input) = validate_hotkeys(config)?;
        if !config.general.hotkey_enabled {
            return Ok(Self::default());
        }
        Ok(Self {
            translate: Some(translate),
            ocr,
            input: Some(input),
        })
    }

    fn entries(self) -> Vec<(BindingKind, Shortcut)> {
        let mut out = Vec::new();
        if let Some(shortcut) = self.translate {
            out.push((BindingKind::Translate, shortcut));
        }
        if let Some(shortcut) = self.ocr {
            out.push((BindingKind::Ocr, shortcut));
        }
        if let Some(shortcut) = self.input {
            out.push((BindingKind::Input, shortcut));
        }
        out
    }

    fn get(self, kind: BindingKind) -> Option<Shortcut> {
        match kind {
            BindingKind::Translate => self.translate,
            BindingKind::Ocr => self.ocr,
            BindingKind::Input => self.input,
        }
    }

    fn set(&mut self, kind: BindingKind, shortcut: Option<Shortcut>) {
        match kind {
            BindingKind::Translate => self.translate = shortcut,
            BindingKind::Ocr => self.ocr = shortcut,
            BindingKind::Input => self.input = shortcut,
        }
    }
}

/// Last successfully applied shortcuts, used to roll back failed updates.
#[derive(Default)]
pub struct HotkeyRegistryState {
    inner: Mutex<HotkeyBindings>,
}

struct HotkeyLabels {
    translate: String,
    ocr: String,
    input: String,
}

impl HotkeyLabels {
    fn from_config(config: &AppConfig) -> Self {
        Self {
            translate: config.general.hotkey_translate.trim().to_string(),
            ocr: config.general.hotkey_ocr.trim().to_string(),
            input: config.general.hotkey_input.trim().to_string(),
        }
    }

    fn get(&self, kind: BindingKind) -> &str {
        match kind {
            BindingKind::Translate => &self.translate,
            BindingKind::Ocr => &self.ocr,
            BindingKind::Input => &self.input,
        }
    }
}

fn register_binding(
    app: &AppHandle,
    kind: BindingKind,
    shortcut: Shortcut,
    label: Option<&str>,
) -> Result<(), String> {
    let gs = app.global_shortcut();
    let error = |e: tauri_plugin_global_shortcut::Error| {
        let name = match kind {
            BindingKind::Translate => "划词",
            BindingKind::Ocr => "OCR",
            BindingKind::Input => "输入翻译",
        };
        match label {
            Some(raw) if !raw.is_empty() => {
                format!("注册{name}热键 `{raw}` 失败（可能被占用）: {e}")
            }
            _ => format!("恢复{name}热键失败: {e}"),
        }
    };
    let result = match kind {
        BindingKind::Translate => {
            gs.on_shortcut(shortcut, on_release(capture_cmd::run_capture_and_show_popup))
        }
        BindingKind::Ocr => gs.on_shortcut(shortcut, on_release(capture_cmd::run_ocr_and_show_popup)),
        BindingKind::Input => gs.on_shortcut(shortcut, on_release(show_input_popup)),
    };
    result.map_err(error)
}

/// Swap from `old` to `desired` bindings; on failure restore `old` and report
/// the actual resulting bindings.
fn apply_bindings(
    app: &AppHandle,
    old: HotkeyBindings,
    desired: HotkeyBindings,
    labels: &HotkeyLabels,
) -> (HotkeyBindings, Result<(), String>) {
    let gs = app.global_shortcut();
    let mut actual = old;
    let mut removed: Vec<(BindingKind, Shortcut)> = Vec::new();

    for (kind, shortcut) in old.entries() {
        if desired.get(kind) == Some(shortcut) {
            continue;
        }
        if gs.is_registered(shortcut) {
            if let Err(err) = gs.unregister(shortcut) {
                for (rk, rs) in removed.iter().rev() {
                    match register_binding(app, *rk, *rs, None) {
                        Ok(()) => actual.set(*rk, Some(*rs)),
                        Err(rollback_err) => {
                            eprintln!("[look-translate] hotkey rollback failed: {rollback_err}");
                            actual.set(*rk, None);
                        }
                    }
                }
                return (actual, Err(format!("更新热键失败: {err}")));
            }
        }
        actual.set(kind, None);
        removed.push((kind, shortcut));
    }

    let mut added: Vec<(BindingKind, Shortcut)> = Vec::new();
    for (kind, shortcut) in desired.entries() {
        if old.get(kind) == Some(shortcut) {
            continue;
        }
        match register_binding(app, kind, shortcut, Some(labels.get(kind))) {
            Ok(()) => {
                actual.set(kind, Some(shortcut));
                added.push((kind, shortcut));
            }
            Err(err) => {
                for (ak, ash) in added.iter().rev() {
                    if gs.is_registered(*ash) {
                        let _ = gs.unregister(*ash);
                    }
                    actual.set(*ak, None);
                }
                for (rk, rsh) in removed.iter().rev() {
                    match register_binding(app, *rk, *rsh, None) {
                        Ok(()) => actual.set(*rk, Some(*rsh)),
                        Err(rollback_err) => {
                            eprintln!("[look-translate] hotkey rollback failed: {rollback_err}");
                            actual.set(*rk, None);
                        }
                    }
                }
                return (actual, Err(err));
            }
        }
    }

    (actual, Ok(()))
}

/// Transactionally switch registered shortcuts to match `config`.
/// On registration failure the previous registrations are restored.
pub fn apply(app: &AppHandle, config: &AppConfig) -> Result<(), String> {
    let desired = HotkeyBindings::from_config(config)?;
    let labels = HotkeyLabels::from_config(config);
    let state = app.state::<HotkeyRegistryState>();
    let mut guard = state
        .inner
        .lock()
        .map_err(|_| "hotkey registry lock poisoned".to_string())?;
    let old = *guard;
    let (actual, result) = apply_bindings(app, old, desired, &labels);
    *guard = actual;
    result
}

pub fn emit_status(app: &AppHandle) {
    if let Ok(snapshot) = status(app) {
        let _ = app.emit("hotkeys-updated", &snapshot);
    }
}

/// Parse before changing registrations, including aliases such as Ctrl/Control.
pub fn validate_hotkeys(
    config: &AppConfig,
) -> Result<(Shortcut, Option<Shortcut>, Shortcut), String> {
    let translate = validate_shortcut(&config.general.hotkey_translate)?;
    let ocr = if config.general.hotkey_ocr.trim().is_empty() {
        None
    } else {
        Some(validate_shortcut(&config.general.hotkey_ocr)?)
    };
    let input = validate_shortcut(&config.general.hotkey_input)?;
    if ocr.as_ref() == Some(&translate) || ocr.as_ref() == Some(&input) || translate == input {
        return Err("划词、OCR 和输入翻译热键不能相同".into());
    }
    Ok((translate, ocr, input))
}

pub fn apply_from_state(app: &AppHandle) -> Result<(), String> {
    let state = app.state::<ConfigState>();
    let config = state
        .config
        .read()
        .map_err(|_| "config lock poisoned".to_string())?
        .clone();
    apply(app, &config)
}

pub fn status(app: &AppHandle) -> Result<HotkeyStatus, String> {
    let state = app.state::<ConfigState>();
    let config = state
        .config
        .read()
        .map_err(|_| "config lock poisoned".to_string())?;
    let enabled = config.general.hotkey_enabled;
    let translate = config.general.hotkey_translate.clone();
    let ocr = config.general.hotkey_ocr.clone();
    let input = config.general.hotkey_input.clone();
    let input_registered = enabled
        && validate_shortcut(&input)
            .map(|s| app.global_shortcut().is_registered(s))
            .unwrap_or(false);

    let translate_registered = if enabled {
        validate_shortcut(&translate)
            .ok()
            .map(|s| app.global_shortcut().is_registered(s))
            .unwrap_or(false)
    } else {
        false
    };
    let ocr_registered = if enabled && !ocr.trim().is_empty() {
        validate_shortcut(&ocr)
            .ok()
            .map(|s| app.global_shortcut().is_registered(s))
            .unwrap_or(false)
    } else {
        false
    };

    Ok(HotkeyStatus {
        enabled,
        translate,
        ocr,
        input,
        input_registered,
        translate_registered,
        ocr_registered,
        registered: translate_registered,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_default_hotkeys() {
        assert!(validate_shortcut(DEFAULT_TRANSLATE_HOTKEY).is_ok());
        assert!(validate_shortcut(DEFAULT_OCR_HOTKEY).is_ok());
        assert!(validate_shortcut("ctrl+shift+d").is_ok());
        assert!(validate_hotkeys(&AppConfig::default()).is_ok());
    }

    #[test]
    fn rejects_conflicting_input_shortcuts() {
        let mut config = AppConfig::default();
        config.general.hotkey_input = "Control+Shift+D".into();
        assert!(validate_shortcut(&config.general.hotkey_input).is_ok());
        assert!(validate_hotkeys(&config).is_err());
        config.general.hotkey_input = config.general.hotkey_ocr.clone();
        assert!(validate_hotkeys(&config).is_err());
        config.general.hotkey_input = String::new();
        assert!(validate_hotkeys(&config).is_err());
    }

    #[test]
    fn rejects_empty_and_invalid() {
        assert!(validate_shortcut("").is_err());
        assert!(validate_shortcut("NotAKey").is_err());
        assert!(validate_shortcut("Ctrl+Shift+D+A").is_err());
        assert!(validate_shortcut("A").is_err());
        assert!(validate_shortcut("1").is_err());
        assert!(validate_shortcut("Ctrl+D").is_ok());
    }
}
