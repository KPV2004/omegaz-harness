use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, anyhow};
use directories::BaseDirs;
use serde::{Deserialize, Serialize};

/// ระดับความเป็นส่วนตัวของแต่ละ Profile
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum PrivacyLevel {
    Standard,
    Strict,
}

/// การตั้งค่าเฉพาะของแต่ละ Provider ใน `[providers.<id>]`
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct ProviderSettings {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub api_key_env: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub base_url: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub default_model: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub effort: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub timeout_secs: Option<u64>,
}

/// ค่าตั้งต้นของแต่ละ Profile (แยก model, key, knowledge, privacy)
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ProfileConfig {
    pub provider: String,
    pub model: String,
    #[serde(default)]
    pub api_key_env: String,
    pub knowledge_dir: String,
    pub privacy: PrivacyLevel,
    #[serde(default)]
    pub allowed_providers: Vec<String>,
}

/// ค่าเริ่มต้นของ Theme ID เมื่อไม่ได้ระบุใน config.toml
fn default_theme_id() -> String {
    crate::themes::DEFAULT_THEME_ID.to_string()
}

fn default_light_theme_id() -> String {
    "paper-light".to_string()
}

fn default_ui_scale() -> u32 {
    100
}

fn default_content_width() -> String {
    "comfortable".to_string()
}

fn default_true() -> bool {
    true
}

/// App-wide UI preferences in `[ui]`. Every field has a default, so older config files load.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct UiSettings {
    /// Switch between `light_theme` and `dark_theme` with the OS appearance instead of using `theme`.
    #[serde(default)]
    pub follow_system_theme: bool,
    #[serde(default = "default_light_theme_id")]
    pub light_theme: String,
    #[serde(default = "default_theme_id")]
    pub dark_theme: String,
    /// Interface zoom in percent (text, controls and code alike).
    #[serde(default = "default_ui_scale")]
    pub ui_scale: u32,
    /// Width of the Chat / Cowork reading column: "comfortable" | "wide" | "full".
    #[serde(default = "default_content_width")]
    pub content_width: String,
    /// System notifications when a Cowork task needs you and omegaZ isn't focused.
    #[serde(default = "default_true")]
    pub notifications: bool,
}

impl Default for UiSettings {
    fn default() -> Self {
        Self {
            follow_system_theme: false,
            light_theme: default_light_theme_id(),
            dark_theme: default_theme_id(),
            ui_scale: default_ui_scale(),
            content_width: default_content_width(),
            notifications: true,
        }
    }
}

impl UiSettings {
    /// UI scale steps offered in Settings; anything else is snapped to the nearest one.
    pub const SCALES: [u32; 5] = [90, 100, 110, 125, 150];

    /// Content widths offered in Settings; anything else falls back to "comfortable".
    pub const CONTENT_WIDTHS: [&'static str; 3] = ["comfortable", "wide", "full"];

    pub fn normalized(mut self) -> Self {
        if !Self::CONTENT_WIDTHS.contains(&self.content_width.as_str()) {
            self.content_width = default_content_width();
        }
        self.ui_scale = *Self::SCALES
            .iter()
            .min_by_key(|s| s.abs_diff(self.ui_scale))
            .unwrap_or(&100);
        self
    }
}

/// `[research]`: web search for research. The key itself stays in an environment variable.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct ResearchSettings {
    /// "tavily" | "brave" | "exa" | "none"; unset = the first provider whose key is set
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub search_provider: Option<String>,
    /// env var holding the key, when not the provider's default (TAVILY_API_KEY…)
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub api_key_env: Option<String>,
}

/// โครงสร้างหลักของไฟล์ ~/.omegaz/config.toml
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Config {
    pub default_profile: String,
    #[serde(default = "default_theme_id")]
    pub theme: String,
    pub profiles: BTreeMap<String, ProfileConfig>,
    #[serde(default)]
    pub providers: BTreeMap<String, ProviderSettings>,
    #[serde(default)]
    pub ui: UiSettings,
    #[serde(default)]
    pub research: ResearchSettings,
}

impl Config {
    /// สร้าง Config เริ่มต้นที่มี 3 profiles: company, personal, study
    pub fn default_template() -> Self {
        let mut profiles = BTreeMap::new();

        profiles.insert(
            "personal".to_string(),
            ProfileConfig {
                provider: "agy-cli".to_string(),
                model: "auto".to_string(),
                api_key_env: String::new(),
                knowledge_dir: "profiles/personal/knowledge".to_string(),
                privacy: PrivacyLevel::Standard,
                allowed_providers: Vec::new(),
            },
        );

        profiles.insert(
            "company".to_string(),
            ProfileConfig {
                provider: "agy-cli".to_string(),
                model: "auto".to_string(),
                api_key_env: String::new(),
                knowledge_dir: "profiles/company/knowledge".to_string(),
                privacy: PrivacyLevel::Strict,
                allowed_providers: Vec::new(),
            },
        );

        profiles.insert(
            "study".to_string(),
            ProfileConfig {
                provider: "agy-cli".to_string(),
                model: "auto".to_string(),
                api_key_env: String::new(),
                knowledge_dir: "profiles/study/knowledge".to_string(),
                privacy: PrivacyLevel::Standard,
                allowed_providers: Vec::new(),
            },
        );

        Self {
            default_profile: "personal".to_string(),
            theme: default_theme_id(),
            profiles,
            providers: BTreeMap::new(),
            ui: UiSettings::default(),
            research: ResearchSettings::default(),
        }
    }

    /// คืน reference (&ProfileConfig) ที่ยืมมาจาก self (ไม่ต้อง clone!)
    pub fn get_profile(&self, name: &str) -> Option<&ProfileConfig> {
        self.profiles.get(name)
    }
}

/// หา path ของโฟลเดอร์ ~/.omegaz (รองรับ env OMEGAZ_HOME สำหรับเทสต์/override)
pub fn omegaz_home() -> Result<PathBuf> {
    if let Ok(custom) = std::env::var("OMEGAZ_HOME") {
        return Ok(PathBuf::from(custom));
    }

    let base_dirs = BaseDirs::new().ok_or_else(|| anyhow!("ไม่สามารถหา Home directory ได้"))?;
    Ok(base_dirs.home_dir().join(".omegaz"))
}

/// สร้างโฟลเดอร์ ~/.omegaz, โฟลเดอร์ knowledge ของแต่ละ profile, และไฟล์ config.toml
/// รับ home เป็น &Path (ยืมอ่าน) ไม่ต้องรับ PathBuf (ไม่ต้องย้าย ownership)
pub fn init_config(home: &Path) -> Result<(PathBuf, bool)> {
    fs::create_dir_all(home).with_context(|| format!("สร้างโฟลเดอร์ {} ไม่สำเร็จ", home.display()))?;

    let config_path = home.join("config.toml");
    if config_path.exists() {
        return Ok((config_path, false));
    }

    let default_cfg = Config::default_template();

    // สร้างโฟลเดอร์ knowledge ให้แต่ละ profile ล่วงหน้า
    for profile in default_cfg.profiles.values() {
        let dir = home.join(&profile.knowledge_dir);
        fs::create_dir_all(&dir)
            .with_context(|| format!("สร้างโฟลเดอร์ knowledge {} ไม่สำเร็จ", dir.display()))?;
    }

    let toml_text = toml::to_string_pretty(&default_cfg).context("แปลง Config เป็น TOML ไม่สำเร็จ")?;
    fs::write(&config_path, toml_text)
        .with_context(|| format!("เขียนไฟล์ {} ไม่สำเร็จ", config_path.display()))?;

    Ok((config_path, true))
}

/// บันทึก Config เป็นไฟล์ TOML ที่ `<home>/config.toml` (สร้างโฟลเดอร์ให้ถ้ายังไม่มี)
pub fn save_config(home: &Path, cfg: &Config) -> Result<PathBuf> {
    fs::create_dir_all(home).with_context(|| format!("สร้างโฟลเดอร์ {} ไม่สำเร็จ", home.display()))?;

    let config_path = home.join("config.toml");
    let toml_text = toml::to_string_pretty(cfg).context("แปลง Config เป็น TOML ไม่สำเร็จ")?;
    fs::write(&config_path, toml_text)
        .with_context(|| format!("เขียนไฟล์ {} ไม่สำเร็จ", config_path.display()))?;

    Ok(config_path)
}

/// โหลดและ parse ไฟล์ config.toml
pub fn load_config(home: &Path) -> Result<Config> {
    let config_path = home.join("config.toml");
    let raw = fs::read_to_string(&config_path).with_context(|| {
        format!(
            "อ่านไฟล์ {} ไม่ได้ — ลองรัน `omegaz init` ก่อนนะครับ",
            config_path.display()
        )
    })?;

    let cfg: Config = toml::from_str(&raw)
        .with_context(|| format!("รูปแบบ TOML ใน {} ไม่ถูกต้อง", config_path.display()))?;
    Ok(cfg)
}

#[cfg(test)]
mod ui_settings_tests {
    use super::*;

    #[test]
    fn config_without_ui_section_gets_defaults() {
        let raw = r#"
default_profile = "personal"
[profiles.personal]
provider = "ollama"
model = "auto"
knowledge_dir = "profiles/personal/knowledge"
privacy = "standard"
"#;
        let cfg: Config = toml::from_str(raw).expect("old config parses");
        assert_eq!(cfg.ui, UiSettings::default());
        assert!(cfg.ui.notifications);
        assert_eq!(cfg.ui.ui_scale, 100);
    }

    #[test]
    fn ui_scale_snaps_to_offered_steps() {
        let ui = UiSettings {
            ui_scale: 117,
            ..UiSettings::default()
        }
        .normalized();
        assert_eq!(ui.ui_scale, 110);
        let ui = UiSettings {
            ui_scale: 400,
            ..UiSettings::default()
        }
        .normalized();
        assert_eq!(ui.ui_scale, 150);
    }

    #[test]
    fn content_width_defaults_and_rejects_unknown_values() {
        assert_eq!(UiSettings::default().content_width, "comfortable");
        let wide = UiSettings {
            content_width: "wide".into(),
            ..UiSettings::default()
        };
        assert_eq!(wide.normalized().content_width, "wide");
        let unknown = UiSettings {
            content_width: "huge".into(),
            ..UiSettings::default()
        };
        assert_eq!(unknown.normalized().content_width, "comfortable");
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{SystemTime, UNIX_EPOCH};

    fn temp_home(tag: &str) -> PathBuf {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        std::env::temp_dir().join(format!("omegaz-config-test-{tag}-{nanos}"))
    }

    #[test]
    fn save_and_load_config_roundtrip_with_provider_settings() {
        let home = temp_home("roundtrip");
        let mut cfg = Config::default_template();
        cfg.providers.insert(
            "ollama".to_string(),
            ProviderSettings {
                api_key_env: None,
                base_url: Some("http://127.0.0.1:11434".to_string()),
                default_model: Some("qwen2.5-coder".to_string()),
                effort: None,
                timeout_secs: Some(60),
            },
        );

        let saved_path = save_config(&home, &cfg).expect("save_config should succeed");
        assert!(saved_path.exists());

        let raw = fs::read_to_string(&saved_path).unwrap();
        assert!(raw.contains("[providers.ollama]"));

        let loaded = load_config(&home).expect("load_config should succeed");
        assert_eq!(loaded.default_profile, "personal");
        assert_eq!(loaded.theme, "obsidian-dark");
        assert_eq!(loaded.profiles["personal"].api_key_env, "");
        assert_eq!(loaded.profiles["company"].api_key_env, "");
        assert!(loaded.profiles["company"].allowed_providers.is_empty());
        assert_eq!(loaded.profiles["study"].api_key_env, "");

        let ollama = loaded
            .providers
            .get("ollama")
            .expect("ollama settings present");
        assert_eq!(ollama.base_url.as_deref(), Some("http://127.0.0.1:11434"));
        assert_eq!(ollama.default_model.as_deref(), Some("qwen2.5-coder"));
        assert_eq!(ollama.timeout_secs, Some(60));
        assert_eq!(ollama.api_key_env, None);
        assert_eq!(ollama.effort, None);

        let _ = fs::remove_dir_all(&home);
    }

    #[test]
    fn profile_config_allows_omitted_api_key_env() {
        let raw = r#"
default_profile = "local"

[profiles.local]
provider = "ollama"
model = "llama3.2"
knowledge_dir = "profiles/local/knowledge"
privacy = "strict"
"#;
        let cfg: Config = toml::from_str(raw).expect("TOML without api_key_env should parse");
        assert_eq!(cfg.theme, "obsidian-dark");
        assert_eq!(cfg.profiles["local"].api_key_env, "");
        assert!(cfg.providers.is_empty());
    }
}
