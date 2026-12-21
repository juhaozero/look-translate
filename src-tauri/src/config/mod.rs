//! Portable config under install-dir `data/`.

use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, RwLock};

use serde::{Deserialize, Serialize};

pub const CONFIG_FILE_NAME: &str = "config.toml";
pub const DATA_DIR_NAME: &str = "data";

/// Supported translation engine ids.
pub const BUILTIN_ENGINE_IDS: &[&str] = &[
    "microsoft",
    "microsoft_web",
    "google",
    "google_web",
    "cloudflare",
    "baidu",
    "youdao",
    "deepl",
];

pub fn is_builtin_engine(id: &str) -> bool {
    BUILTIN_ENGINE_IDS
        .iter()
        .any(|builtin| builtin.eq_ignore_ascii_case(id.trim()))
}

#[derive(Debug, Clone)]
pub struct ConfigPaths {
    pub data_dir: PathBuf,
    pub config_path: PathBuf,
}

#[derive(Debug)]
pub struct ConfigState {
    pub paths: ConfigPaths,
    pub config: RwLock<AppConfig>,
    /// Serializes config mutations (save / reload / tray toggle / dictionary install).
    pub mutation: Mutex<()>,
    /// One-shot notice shown by the settings window (e.g. corrupt config recovery).
    pub startup_notice: Mutex<Option<String>>,
}

impl ConfigState {
    pub fn with_notice(paths: ConfigPaths, config: AppConfig, notice: Option<String>) -> Self {
        Self {
            paths,
            config: RwLock::new(config),
            mutation: Mutex::new(()),
            startup_notice: Mutex::new(notice),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(default)]
pub struct AppConfig {
    pub general: GeneralConfig,
    pub engine: EngineConfig,
    pub ocr: OcrConfig,
    pub dictionary: DictionaryConfig,
}

impl Default for AppConfig {
    fn default() -> Self {
        Self {
            general: GeneralConfig::default(),
            engine: EngineConfig::default(),
            ocr: OcrConfig::default(),
            dictionary: DictionaryConfig::default(),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(default)]
pub struct GeneralConfig {
    pub target_lang: String,
    pub source_lang: String,
    pub hotkey_translate: String,
    pub hotkey_ocr: String,
    pub hotkey_input: String,
    pub hotkey_enabled: bool,
    pub follow_system_proxy: bool,
    /// Launch Look Translate when the OS user logs in.
    pub launch_at_startup: bool,
    /// First-run welcome dismissed. Missing in old configs → `true` via Default
    /// (upgrade must not re-show); new `load_or_init` files set this to `false`.
    pub onboarding_done: bool,
}

impl Default for GeneralConfig {
    fn default() -> Self {
        Self {
            target_lang: "zh-CN".into(),
            source_lang: "auto".into(),
            hotkey_translate: "Ctrl+Shift+D".into(),
            hotkey_ocr: "Ctrl+Shift+S".into(),
            hotkey_input: "Ctrl+Shift+T".into(),
            hotkey_enabled: true,
            follow_system_proxy: true,
            launch_at_startup: false,
            // Serde uses Default for missing TOML keys → legacy installs skip welcome.
            onboarding_done: true,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(default)]
pub struct EngineConfig {
    /// Primary / first active engine (kept in sync with `actives[0]`).
    pub active: String,
    /// Engines that run in parallel (order preserved; at least one after normalize).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub actives: Vec<String>,
    /// Microsoft Translator subscription key (stored locally only).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub microsoft_api_key: Option<String>,
    /// Required for regional / multi-service Azure resources.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub microsoft_region: Option<String>,
    /// Google Cloud Translation API v2 key (stored locally only).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub google_api_key: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub deepl_api_key: Option<String>,
    /// Cloudflare Workers / translate-api compatible endpoint.
    #[serde(
        default,
        alias = "self_hosted_endpoint",
        skip_serializing_if = "Option::is_none"
    )]
    pub cloudflare_endpoint: Option<String>,
    /// Optional access secret for the Cloudflare Worker (`SECRET_PASS`).
    #[serde(
        default,
        alias = "self_hosted_secret",
        skip_serializing_if = "Option::is_none"
    )]
    pub cloudflare_secret: Option<String>,
    /// Baidu Translate open platform App ID.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub baidu_app_id: Option<String>,
    /// Baidu Translate open platform secret key.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub baidu_secret: Option<String>,
    /// Youdao Zhiyun application ID (appKey).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub youdao_app_key: Option<String>,
    /// Youdao Zhiyun application secret.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub youdao_app_secret: Option<String>,
}

impl Default for EngineConfig {
    fn default() -> Self {
        Self {
            active: "microsoft".into(),
            actives: vec!["microsoft".into()],
            microsoft_api_key: None,
            microsoft_region: None,
            google_api_key: None,
            deepl_api_key: None,
            cloudflare_endpoint: None,
            cloudflare_secret: None,
            baidu_app_id: None,
            baidu_secret: None,
            youdao_app_key: None,
            youdao_app_secret: None,
        }
    }
}

impl EngineConfig {
    /// Normalized list of engines to run (never empty after config normalize).
    pub fn resolved_actives(&self) -> Vec<String> {
        if !self.actives.is_empty() {
            return self.actives.clone();
        }
        let active = self.active.trim();
        if active.is_empty() {
            vec!["microsoft".into()]
        } else {
            vec![active.to_string()]
        }
    }
}

/// OCR backend: Windows system OCR or Tesseract.js (frontend WASM).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(default)]
pub struct OcrConfig {
    /// `system` | `tesseract`
    pub engine: String,
}

impl Default for OcrConfig {
    fn default() -> Self {
        Self {
            engine: "system".into(),
        }
    }
}

impl OcrConfig {
    pub fn is_tesseract(&self) -> bool {
        self.engine.eq_ignore_ascii_case("tesseract")
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(default)]
pub struct DictionaryConfig {
    pub enabled: bool,
    pub paths: Vec<String>,
}

impl Default for DictionaryConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            paths: Vec::new(),
        }
    }
}

/// Resolve portable `data/` next to the running executable.
pub fn resolve_paths() -> Result<ConfigPaths, String> {
    let exe = std::env::current_exe().map_err(|e| format!("resolve executable path: {e}"))?;
    let install_dir = exe
        .parent()
        .ok_or_else(|| "executable has no parent directory".to_string())?;
    let data_dir = install_dir.join(DATA_DIR_NAME);
    let config_path = data_dir.join(CONFIG_FILE_NAME);
    Ok(ConfigPaths {
        data_dir,
        config_path,
    })
}

pub fn ensure_data_dir(paths: &ConfigPaths) -> Result<(), String> {
    fs::create_dir_all(&paths.data_dir)
        .map_err(|e| format!("create data dir {}: {e}", paths.data_dir.display()))
}

#[cfg(test)]
pub fn load_or_init(paths: &ConfigPaths) -> Result<AppConfig, String> {
    load_or_init_with_recovery(paths).map(|(config, _)| config)
}

pub fn load_or_init_with_recovery(
    paths: &ConfigPaths,
) -> Result<(AppConfig, Option<String>), String> {
    ensure_data_dir(paths)?;
    if paths.config_path.exists() {
        match load_from_path(&paths.config_path) {
            Ok(config) => Ok((config, None)),
            Err(err) => recover_corrupt_config(paths, err).map(|(config, notice)| {
                (config, Some(notice))
            }),
        }
    } else {
        let mut config = AppConfig::default();
        // Fresh install: show first-run welcome once.
        config.general.onboarding_done = false;
        save_to_path(&paths.config_path, &config)?;
        Ok((config, None))
    }
}

fn recover_corrupt_config(
    paths: &ConfigPaths,
    load_error: String,
) -> Result<(AppConfig, String), String> {
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let backup_path = paths.data_dir.join(format!("config.toml.corrupt-{nanos}"));
    let backup_result = fs::rename(&paths.config_path, &backup_path);
    let config = AppConfig::default();
    let save_result = save_to_path(&paths.config_path, &config);

    let backup_desc = match &backup_result {
        Ok(()) => format!("已备份为 {}", backup_path.display()),
        Err(err) => format!("备份原文件失败: {err}"),
    };
    let save_desc = match &save_result {
        Ok(()) => "已写入默认配置".to_string(),
        Err(err) => format!("写入默认配置失败: {err}"),
    };
    let notice = format!(
        "配置文件读取失败（{load_error}），{backup_desc}，{save_desc}。"
    );
    append_recovery_log(paths, &notice);
    eprintln!("[look-translate] {notice}");
    Ok((config, notice))
}

fn append_recovery_log(paths: &ConfigPaths, message: &str) {
    let log_dir = paths.data_dir.join("logs");
    if fs::create_dir_all(&log_dir).is_err() {
        return;
    }
    if let Ok(mut file) = fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(log_dir.join("config-recovery.log"))
    {
        let _ = writeln!(
            file,
            "{:?} {message}",
            std::time::SystemTime::now()
        );
    }
}

pub fn load_from_path(path: &Path) -> Result<AppConfig, String> {
    let raw =
        fs::read_to_string(path).map_err(|e| format!("read config {}: {e}", path.display()))?;
    parse_config(&raw)
}

pub fn save_to_path(path: &Path, config: &AppConfig) -> Result<(), String> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)
            .map_err(|e| format!("create config parent {}: {e}", parent.display()))?;
    }
    let raw = serialize_config(config)?;
    let tmp_path = atomic_temp_path(path);
    let write_result = (|| -> Result<(), String> {
        let mut file = fs::File::create(&tmp_path)
            .map_err(|e| format!("create config temp {}: {e}", tmp_path.display()))?;
        file.write_all(raw.as_bytes())
            .map_err(|e| format!("write config temp {}: {e}", tmp_path.display()))?;
        file.sync_all()
            .map_err(|e| format!("sync config temp {}: {e}", tmp_path.display()))?;
        Ok(())
    })();
    if let Err(err) = write_result {
        let _ = fs::remove_file(&tmp_path);
        return Err(err);
    }
    if let Err(err) = fs::rename(&tmp_path, path) {
        let _ = fs::remove_file(&tmp_path);
        return Err(format!("replace config {}: {err}", path.display()));
    }
    Ok(())
}

fn atomic_temp_path(path: &Path) -> PathBuf {
    let file_name = path
        .file_name()
        .and_then(|name| name.to_str())
        .unwrap_or(CONFIG_FILE_NAME);
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    path.with_file_name(format!(
        ".{file_name}.{}.{nanos}.tmp",
        std::process::id()
    ))
}

pub fn normalize_config(mut config: AppConfig) -> AppConfig {
    normalize_config_langs(&mut config);
    config
}

pub fn parse_config(raw: &str) -> Result<AppConfig, String> {
    let config: AppConfig = toml::from_str(raw).map_err(|e| format!("parse config: {e}"))?;
    Ok(normalize_config(config))
}

pub fn serialize_config(config: &AppConfig) -> Result<String, String> {
    let normalized = normalize_config(config.clone());
    let body = toml::to_string_pretty(&normalized).map_err(|e| format!("serialize config: {e}"))?;
    Ok(format!(
        "# Look Translate portable config. Do not commit API keys.\n{body}"
    ))
}

/// Rewrite legacy Microsoft-style Chinese tags to Google-style.
fn normalize_config_langs(config: &mut AppConfig) {
    use crate::lang::normalize_lang_code;
    use std::collections::HashSet;

    config.general.target_lang = normalize_lang_code(&config.general.target_lang);
    if config.general.target_lang.is_empty() {
        config.general.target_lang = "zh-CN".into();
    }
    config.general.source_lang = normalize_lang_code(&config.general.source_lang);
    if config.general.source_lang.is_empty() {
        config.general.source_lang = "auto".into();
    }
    let engine = config.ocr.engine.trim().to_ascii_lowercase();
    config.ocr.engine = match engine.as_str() {
        "tesseract" => "tesseract".into(),
        _ => "system".into(),
    };

    // Parallel engine list: empty actives → fall back to single `active`.
    let mut raw: Vec<String> = if config.engine.actives.is_empty() {
        let a = config.engine.active.trim();
        if a.is_empty() {
            vec!["microsoft".into()]
        } else {
            vec![a.to_string()]
        }
    } else {
        config.engine.actives.clone()
    };

    let mut seen = HashSet::new();
    let mut cleaned = Vec::new();
    for id in raw.drain(..) {
        let mut id = id.trim().to_string();
        if id.is_empty() {
            continue;
        }
        // Legacy engine id from earlier builds.
        if id.eq_ignore_ascii_case("self_hosted") {
            id = "cloudflare".into();
        }
        let key = id.to_ascii_lowercase();
        if is_builtin_engine(&key) && seen.insert(key.clone()) {
            cleaned.push(key);
        }
    }
    if cleaned.is_empty() {
        cleaned.push("microsoft_web".into());
    }
    config.engine.actives = cleaned.clone();
    config.engine.active = cleaned[0].clone();
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{SystemTime, UNIX_EPOCH};

    #[test]
    fn default_roundtrip() {
        let config = AppConfig::default();
        let raw = serialize_config(&config).unwrap();
        let parsed = parse_config(&raw).unwrap();
        assert_eq!(parsed, config);
    }

    #[test]
    fn partial_toml_fills_defaults() {
        let raw = r#"
[general]
target_lang = "en"

[engine]
active = "microsoft"
"#;
        let parsed = parse_config(raw).unwrap();
        assert_eq!(parsed.general.target_lang, "en");
        assert_eq!(parsed.general.source_lang, "auto");
        assert_eq!(parsed.general.hotkey_input, "Ctrl+Shift+T");
        assert!(parsed.general.hotkey_enabled);
        assert!(parsed.dictionary.enabled);
        assert!(parsed.dictionary.paths.is_empty());
        assert_eq!(parsed.ocr.engine, "system");
        assert_eq!(parsed.engine.actives, vec!["microsoft".to_string()]);
        assert_eq!(parsed.engine.active, "microsoft");
    }

    #[test]
    fn load_or_init_creates_file() {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let data_dir = std::env::temp_dir().join(format!("look-translate-config-{nanos}"));
        let paths = ConfigPaths {
            config_path: data_dir.join(CONFIG_FILE_NAME),
            data_dir,
        };

        let config = load_or_init(&paths).unwrap();
        assert!(paths.config_path.exists());
        assert_eq!(config.general.target_lang, "zh-CN");
        assert!(!config.general.onboarding_done);

        let reloaded = load_from_path(&paths.config_path).unwrap();
        assert_eq!(reloaded, config);

        let _ = fs::remove_dir_all(&paths.data_dir);
    }

    #[test]
    fn legacy_config_without_onboarding_flag_is_done() {
        let raw = "[general]\ntarget_lang = \"zh-CN\"\n[engine]\nactive = \"microsoft_web\"\n";
        let config = parse_config(raw).unwrap();
        assert!(config.general.onboarding_done);
    }

    #[test]
    fn load_or_init_preserves_existing_portable_data() {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let data_dir = std::env::temp_dir().join(format!("look-translate-preserve-{nanos}"));
        let paths = ConfigPaths {
            config_path: data_dir.join(CONFIG_FILE_NAME),
            data_dir,
        };
        ensure_data_dir(&paths).unwrap();
        let original = "# Keep user comments too\n[general]\ntarget_lang = \"ja\"\n[engine]\nactive = \"google\"\ngoogle_api_key = \"test-only-key\"\n";
        fs::write(&paths.config_path, original).unwrap();
        let dicts = paths.data_dir.join("dicts");
        fs::create_dir_all(&dicts).unwrap();
        fs::write(dicts.join("custom.mdx"), b"existing dictionary").unwrap();

        let config = load_or_init(&paths).unwrap();
        assert_eq!(config.general.target_lang, "ja");
        assert_eq!(
            config.engine.google_api_key.as_deref(),
            Some("test-only-key")
        );
        assert_eq!(fs::read_to_string(&paths.config_path).unwrap(), original);
        assert_eq!(
            fs::read(dicts.join("custom.mdx")).unwrap(),
            b"existing dictionary"
        );

        fs::remove_dir_all(&paths.data_dir).unwrap();
    }

    #[test]
    fn legacy_chinese_codes_normalize() {
        let raw = r#"
[general]
target_lang = "zh-Hans"
source_lang = "zh-Hant"
"#;
        let parsed = parse_config(raw).unwrap();
        assert_eq!(parsed.general.target_lang, "zh-CN");
        assert_eq!(parsed.general.source_lang, "zh-TW");
    }

    #[test]
    fn legacy_self_hosted_migrates_to_cloudflare() {
        let raw = r#"
[engine]
active = "self_hosted"
self_hosted_endpoint = "https://example.workers.dev/"
self_hosted_secret = "s3cret"
"#;
        let parsed = parse_config(raw).unwrap();
        assert_eq!(parsed.engine.active, "cloudflare");
        assert_eq!(parsed.engine.actives, vec!["cloudflare".to_string()]);
        assert_eq!(
            parsed.engine.cloudflare_endpoint.as_deref(),
            Some("https://example.workers.dev/")
        );
        assert_eq!(parsed.engine.cloudflare_secret.as_deref(), Some("s3cret"));
    }

    #[test]
    fn actives_list_normalizes_and_syncs_active() {
        let raw = r#"
[engine]
actives = ["google_web", "microsoft_web", "google_web", "self_hosted"]
"#;
        let parsed = parse_config(raw).unwrap();
        assert_eq!(
            parsed.engine.actives,
            vec![
                "google_web".to_string(),
                "microsoft_web".to_string(),
                "cloudflare".to_string()
            ]
        );
        assert_eq!(parsed.engine.active, "google_web");
    }

    #[test]
    fn corrupt_config_is_backed_up_and_recovered() {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let data_dir = std::env::temp_dir().join(format!("look-translate-corrupt-{nanos}"));
        let paths = ConfigPaths {
            config_path: data_dir.join(CONFIG_FILE_NAME),
            data_dir: data_dir.clone(),
        };
        ensure_data_dir(&paths).unwrap();
        fs::write(&paths.config_path, "[general\ntarget_lang = [broken").unwrap();

        let (config, notice) = load_or_init_with_recovery(&paths).unwrap();
        assert!(notice.is_some());
        assert_eq!(config, AppConfig::default());
        assert_eq!(load_from_path(&paths.config_path).unwrap(), AppConfig::default());
        let backups = fs::read_dir(&data_dir)
            .unwrap()
            .filter_map(|entry| entry.ok())
            .filter(|entry| {
                entry
                    .file_name()
                    .to_string_lossy()
                    .starts_with("config.toml.corrupt-")
            })
            .count();
        assert_eq!(backups, 1);
        assert!(data_dir.join("logs").join("config-recovery.log").is_file());
        let _ = fs::remove_dir_all(&data_dir);
    }

    #[test]
    fn save_to_path_leaves_no_temp_files() {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let data_dir = std::env::temp_dir().join(format!("look-translate-atomic-{nanos}"));
        let paths = ConfigPaths {
            config_path: data_dir.join(CONFIG_FILE_NAME),
            data_dir: data_dir.clone(),
        };
        let config = AppConfig::default();
        save_to_path(&paths.config_path, &config).unwrap();
        assert_eq!(load_from_path(&paths.config_path).unwrap(), config);
        let names: Vec<String> = fs::read_dir(&data_dir)
            .unwrap()
            .filter_map(|entry| entry.ok())
            .map(|entry| entry.file_name().to_string_lossy().into_owned())
            .collect();
        assert_eq!(names, vec![CONFIG_FILE_NAME.to_string()]);
        let _ = fs::remove_dir_all(&data_dir);
    }

    #[test]
    fn removed_profiles_are_ignored_and_active_engines_migrate() {
        let config = parse_config(
            r#"
[engine]
actives = ["custom", "DEEPL", "google_web"]
deepl_api_key = "test-key:fx"
[engines.custom]
url = "https://example.com/translate"
"#,
        )
        .unwrap();
        assert_eq!(config.engine.actives, vec!["deepl", "google_web"]);
        assert_eq!(config.engine.deepl_api_key.as_deref(), Some("test-key:fx"));
        assert!(!serialize_config(&config).unwrap().contains("[engines."));
        let removed_only = parse_config(
            r#"[engine]
active = "custom""#,
        )
        .unwrap();
        assert_eq!(removed_only.engine.active, "microsoft_web");
    }
}
