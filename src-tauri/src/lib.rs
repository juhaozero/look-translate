mod cache;
mod capture;
mod commands;
mod config;
mod dictionary;
mod hotkey;
mod lang;
mod ocr;
mod translate;
mod tray_state;

use tauri::{
    menu::{CheckMenuItem, Menu, MenuItem},
    tray::{MouseButton, TrayIconBuilder, TrayIconEvent},
    Manager, WindowEvent,
};

use crate::cache::TranslationCacheState;
use crate::capture::CaptureState;
use crate::commands::app_info::{APP_DESCRIPTION, APP_NAME};
use crate::commands::window_cmd::{PopupUiState, SettingsUiState};
use crate::config::{load_or_init_with_recovery, resolve_paths, ConfigState};
use crate::dictionary::{DictionaryInstallState, DictionaryState};
use crate::ocr::OcrSessionState;
use crate::translate::TranslationState;
use crate::tray_state::TrayHotkeyToggle;

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    let paths = resolve_paths().expect("resolve Look Translate data paths");
    let (config, startup_notice) =
        load_or_init_with_recovery(&paths).expect("load Look Translate config");
    let hotkey_enabled = config.general.hotkey_enabled;
    let launch_at_startup = config.general.launch_at_startup;

    tauri::Builder::default()
        // Bundled pages can invoke commands while windows are being created,
        // before setup runs. Register their state before any webview starts.
        .manage(ConfigState::with_notice(paths, config, startup_notice))
        .manage(CaptureState::default())
        .manage(TranslationState::default())
        .manage(TranslationCacheState::default())
        .manage(DictionaryState::default())
        .manage(DictionaryInstallState::default())
        .manage(OcrSessionState::default())
        .manage(PopupUiState::default())
        .manage(SettingsUiState::default())
        .manage(hotkey::HotkeyRegistryState::default())
        .plugin(tauri_plugin_global_shortcut::Builder::new().build())
        .plugin(tauri_plugin_dialog::init())
        .plugin(tauri_plugin_autostart::init(
            tauri_plugin_autostart::MacosLauncher::LaunchAgent,
            None,
        ))
        .invoke_handler(tauri::generate_handler![
            commands::app_info::get_app_info,
            commands::window_cmd::show_settings_window,
            commands::window_cmd::take_settings_nav,
            commands::window_cmd::show_onboarding_window,
            commands::window_cmd::complete_onboarding_window,
            commands::window_cmd::show_popup_window,
            commands::window_cmd::get_popup_input_mode,
            commands::window_cmd::hide_popup_window,
            commands::window_cmd::copy_text,
            commands::config_cmd::get_app_paths,
            commands::config_cmd::get_config,
            commands::config_cmd::take_startup_notice,
            commands::config_cmd::save_config,
            commands::config_cmd::reload_config,
            commands::config_cmd::open_config_file,
            commands::config_cmd::open_log_dir,
            commands::config_cmd::open_data_dir,
            commands::config_cmd::open_url,
            commands::config_cmd::install_recommended_dict,
            commands::config_cmd::cancel_install_recommended_dict,
            commands::hotkey_cmd::get_hotkey_status,
            commands::capture_cmd::get_last_capture,
            commands::capture_cmd::get_ocr_region_hint,
            commands::capture_cmd::confirm_ocr_region,
            commands::capture_cmd::cancel_ocr_select,
            commands::capture_cmd::submit_ocr_text,
            commands::translate_cmd::get_last_translation,
            commands::translate_cmd::list_engines,
            commands::translate_cmd::translate_text,
            commands::translate_cmd::clear_translation_cache,
        ])
        .setup(move |app| {
            app.manage(hotkey::HotkeyDispatcher::start(app.handle())?);
            if let Err(err) = hotkey::apply_from_state(app.handle()) {
                eprintln!("[look-translate] hotkey apply failed on startup: {err}");
            }
            hotkey::emit_status(app.handle());
            if let Err(err) =
                commands::config_cmd::sync_launch_at_startup(app.handle(), launch_at_startup)
            {
                eprintln!("[look-translate] autostart sync failed on startup: {err}");
            }

            let settings_item =
                MenuItem::with_id(app, "settings", "设置", true, None::<&str>)?;
            let hotkey_item = CheckMenuItem::with_id(
                app,
                "toggle_hotkey",
                "启用热键",
                true,
                hotkey_enabled,
                None::<&str>,
            )?;
            let quit_item = MenuItem::with_id(app, "quit", "退出", true, None::<&str>)?;
            let menu = Menu::with_items(app, &[&settings_item, &hotkey_item, &quit_item])?;
            app.manage(TrayHotkeyToggle {
                item: hotkey_item.clone(),
            });

            let _tray = TrayIconBuilder::with_id("main")
                .icon(app.default_window_icon().expect("missing default window icon").clone())
                .menu(&menu)
                // Keep the menu on right click so left double-click reaches the handler below.
                .show_menu_on_left_click(false)
                .tooltip(format!("{APP_NAME} - {APP_DESCRIPTION}"))
                .on_menu_event(|app, event| match event.id.as_ref() {
                    "settings" => {
                        let _ = commands::window_cmd::open_settings(app);
                    }
                    "toggle_hotkey" => {
                        let _ = commands::hotkey_cmd::toggle_hotkey_enabled(app);
                    }
                    "quit" => {
                        app.exit(0);
                    }
                    _ => {}
                })
                .on_tray_icon_event(|tray, event| {
                    if let TrayIconEvent::DoubleClick {
                        button: MouseButton::Left,
                        ..
                    } = event
                    {
                        let _ = commands::window_cmd::open_settings(tray.app_handle());
                    }
                })
                .build(app)?;

            // Fresh installs get a one-shot welcome; legacy configs skip it.
            let show_onboarding = app
                .state::<ConfigState>()
                .config
                .read()
                .map(|c| !c.general.onboarding_done)
                .unwrap_or(false);
            if show_onboarding {
                if let Err(err) = commands::window_cmd::open_onboarding(app.handle()) {
                    eprintln!("[look-translate] open onboarding failed: {err}");
                }
            }

            Ok(())
        })
        .on_window_event(|window, event| match event {
            WindowEvent::CloseRequested { api, .. } => {
                // Keep process alive via tray; hide windows instead of destroying them.
                if window.label() == "onboarding" {
                    let _ = commands::window_cmd::complete_onboarding(window.app_handle());
                } else {
                    let _ = window.hide();
                }
                api.prevent_close();
            }
            WindowEvent::Focused(false) if window.label() == "popup" => {
                commands::window_cmd::maybe_hide_popup_on_blur(window.app_handle());
            }
            _ => {}
        })
        .run(tauri::generate_context!())
        .expect("error while running Look Translate");
}
