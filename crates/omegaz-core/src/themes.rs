use std::fs;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};

/// Default active theme ID used when none is configured.
pub const DEFAULT_THEME_ID: &str = "obsidian-dark";

fn default_glass_blur() -> u32 {
    16
}

fn default_surface_opacity() -> u32 {
    78
}

fn default_bg_overlay_opacity() -> u32 {
    55
}

/// Declarative visual design tokens for a local OmegaZ theme.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ThemeTokens {
    pub bg_app: String,
    pub bg_sidebar: String,
    pub bg_surface: String,
    pub bg_input: String,
    pub bg_hover: String,
    pub text_primary: String,
    pub text_secondary: String,
    pub text_muted: String,
    pub border_subtle: String,
    pub border_default: String,
    pub accent: String,
    pub accent_soft: String,
    pub accent_border: String,
    pub radius_sm: String,
    pub radius_md: String,
    pub font_sans: String,
    pub font_mono: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub background_image: Option<String>,
    #[serde(default)]
    pub glass_mode: bool,
    #[serde(default = "default_glass_blur")]
    pub glass_blur: u32,
    #[serde(default = "default_surface_opacity")]
    pub surface_opacity: u32,
    #[serde(default = "default_bg_overlay_opacity")]
    pub bg_overlay_opacity: u32,
}

/// A local declarative theme definition stored in `~/.omegaz/themes/<id>.toml`.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ThemeDefinition {
    pub id: String,
    pub name: String,
    pub mode: String,
    #[serde(default)]
    pub description: String,
    pub tokens: ThemeTokens,
}

const DEFAULT_FONT_SANS: &str =
    "-apple-system, BlinkMacSystemFont, 'Inter', 'Segoe UI', sans-serif";
const DEFAULT_FONT_MONO: &str = "'JetBrains Mono', 'SF Mono', Menlo, Monaco, Consolas, monospace";

/// IDs of the built-in themes. Saving over one of these is avoided in the UI (it saves a
/// copy instead), and deleting its file resets it to the shipped version.
pub fn builtin_theme_ids() -> Vec<String> {
    builtin_themes().into_iter().map(|t| t.id).collect()
}

/// Returns the 6 built-in starter themes.
pub fn builtin_themes() -> Vec<ThemeDefinition> {
    vec![
        ThemeDefinition {
            id: "obsidian-dark".to_string(),
            name: "Obsidian Dark".to_string(),
            mode: "dark".to_string(),
            description: "Calm neutral charcoal with crisp contrast.".to_string(),
            tokens: ThemeTokens {
                bg_app: "#111214".to_string(),
                bg_sidebar: "#16181c".to_string(),
                bg_surface: "#1c1f24".to_string(),
                bg_input: "#14161a".to_string(),
                bg_hover: "#252930".to_string(),
                text_primary: "#f3f4f6".to_string(),
                text_secondary: "#b4bac4".to_string(),
                text_muted: "#89909a".to_string(),
                border_subtle: "rgba(255, 255, 255, 0.07)".to_string(),
                border_default: "rgba(255, 255, 255, 0.14)".to_string(),
                accent: "#60a5fa".to_string(),
                accent_soft: "rgba(96, 165, 250, 0.14)".to_string(),
                accent_border: "rgba(96, 165, 250, 0.35)".to_string(),
                radius_sm: "6px".to_string(),
                radius_md: "10px".to_string(),
                font_sans: DEFAULT_FONT_SANS.to_string(),
                font_mono: DEFAULT_FONT_MONO.to_string(),
                background_image: None,
                glass_mode: false,
                glass_blur: 16,
                surface_opacity: 78,
                bg_overlay_opacity: 55,
            },
        },
        ThemeDefinition {
            id: "paper-light".to_string(),
            name: "Paper Light".to_string(),
            mode: "light".to_string(),
            description: "Crisp warm editorial off-white with high-contrast ink.".to_string(),
            tokens: ThemeTokens {
                bg_app: "#f7f6f2".to_string(),
                bg_sidebar: "#efede6".to_string(),
                bg_surface: "#ffffff".to_string(),
                bg_input: "#ffffff".to_string(),
                bg_hover: "#e8e5dc".to_string(),
                text_primary: "#1c1b18".to_string(),
                text_secondary: "#4e4b45".to_string(),
                text_muted: "#6a665e".to_string(),
                border_subtle: "rgba(28, 27, 24, 0.08)".to_string(),
                border_default: "rgba(28, 27, 24, 0.16)".to_string(),
                accent: "#245dda".to_string(),
                accent_soft: "rgba(37, 99, 235, 0.10)".to_string(),
                accent_border: "rgba(37, 99, 235, 0.30)".to_string(),
                radius_sm: "6px".to_string(),
                radius_md: "10px".to_string(),
                font_sans: DEFAULT_FONT_SANS.to_string(),
                font_mono: DEFAULT_FONT_MONO.to_string(),
                background_image: None,
                glass_mode: false,
                glass_blur: 16,
                surface_opacity: 78,
                bg_overlay_opacity: 55,
            },
        },
        ThemeDefinition {
            id: "midnight-indigo".to_string(),
            name: "Midnight Indigo".to_string(),
            mode: "dark".to_string(),
            description: "Deep slate night palette with soft indigo highlights.".to_string(),
            tokens: ThemeTokens {
                bg_app: "#0d111a".to_string(),
                bg_sidebar: "#111724".to_string(),
                bg_surface: "#171f30".to_string(),
                bg_input: "#101522".to_string(),
                bg_hover: "#1f2940".to_string(),
                text_primary: "#eef2ff".to_string(),
                text_secondary: "#b4bed6".to_string(),
                text_muted: "#8590ad".to_string(),
                border_subtle: "rgba(129, 140, 248, 0.10)".to_string(),
                border_default: "rgba(129, 140, 248, 0.22)".to_string(),
                accent: "#818cf8".to_string(),
                accent_soft: "rgba(129, 140, 248, 0.16)".to_string(),
                accent_border: "rgba(129, 140, 248, 0.40)".to_string(),
                radius_sm: "6px".to_string(),
                radius_md: "10px".to_string(),
                font_sans: DEFAULT_FONT_SANS.to_string(),
                font_mono: DEFAULT_FONT_MONO.to_string(),
                background_image: None,
                glass_mode: false,
                glass_blur: 16,
                surface_opacity: 78,
                bg_overlay_opacity: 55,
            },
        },
        ThemeDefinition {
            id: "forest-sage".to_string(),
            name: "Forest Sage".to_string(),
            mode: "dark".to_string(),
            description: "Dark moss surfaces paired with calm sage and mint accents.".to_string(),
            tokens: ThemeTokens {
                bg_app: "#0f1412".to_string(),
                bg_sidebar: "#141b18".to_string(),
                bg_surface: "#1a2420".to_string(),
                bg_input: "#121916".to_string(),
                bg_hover: "#222f2a".to_string(),
                text_primary: "#edf5f1".to_string(),
                text_secondary: "#b2c7be".to_string(),
                text_muted: "#80998e".to_string(),
                border_subtle: "rgba(110, 231, 183, 0.09)".to_string(),
                border_default: "rgba(110, 231, 183, 0.20)".to_string(),
                accent: "#5eead4".to_string(),
                accent_soft: "rgba(94, 234, 212, 0.14)".to_string(),
                accent_border: "rgba(110, 231, 183, 0.38)".to_string(),
                radius_sm: "6px".to_string(),
                radius_md: "10px".to_string(),
                font_sans: DEFAULT_FONT_SANS.to_string(),
                font_mono: DEFAULT_FONT_MONO.to_string(),
                background_image: None,
                glass_mode: false,
                glass_blur: 16,
                surface_opacity: 78,
                bg_overlay_opacity: 55,
            },
        },
        ThemeDefinition {
            id: "warm-espresso".to_string(),
            name: "Warm Espresso".to_string(),
            mode: "dark".to_string(),
            description: "Warm umber charcoal with roasted terracotta highlights.".to_string(),
            tokens: ThemeTokens {
                bg_app: "#151210".to_string(),
                bg_sidebar: "#1c1815".to_string(),
                bg_surface: "#241f1b".to_string(),
                bg_input: "#181412".to_string(),
                bg_hover: "#2e2722".to_string(),
                text_primary: "#f5efe9".to_string(),
                text_secondary: "#c9bcb0".to_string(),
                text_muted: "#9c8d80".to_string(),
                border_subtle: "rgba(226, 135, 101, 0.10)".to_string(),
                border_default: "rgba(226, 135, 101, 0.22)".to_string(),
                accent: "#e28765".to_string(),
                accent_soft: "rgba(226, 135, 101, 0.16)".to_string(),
                accent_border: "rgba(226, 135, 101, 0.40)".to_string(),
                radius_sm: "6px".to_string(),
                radius_md: "10px".to_string(),
                font_sans: DEFAULT_FONT_SANS.to_string(),
                font_mono: DEFAULT_FONT_MONO.to_string(),
                background_image: None,
                glass_mode: false,
                glass_blur: 16,
                surface_opacity: 78,
                bg_overlay_opacity: 55,
            },
        },
        ThemeDefinition {
            id: "frosted-aurora".to_string(),
            name: "Frosted Aurora".to_string(),
            mode: "dark".to_string(),
            description: "Translucent frosted glass over a deep indigo and teal aurora backdrop.".to_string(),
            tokens: ThemeTokens {
                bg_app: "#0b0f1a".to_string(),
                bg_sidebar: "#101726".to_string(),
                bg_surface: "#151f33".to_string(),
                bg_input: "#0e1524".to_string(),
                bg_hover: "#1e2c47".to_string(),
                text_primary: "#f1f5f9".to_string(),
                text_secondary: "#cbd5e1".to_string(),
                text_muted: "#8b9bb4".to_string(),
                border_subtle: "rgba(255, 255, 255, 0.10)".to_string(),
                border_default: "rgba(255, 255, 255, 0.18)".to_string(),
                accent: "#38bdf8".to_string(),
                accent_soft: "rgba(56, 189, 248, 0.16)".to_string(),
                accent_border: "rgba(56, 189, 248, 0.40)".to_string(),
                radius_sm: "6px".to_string(),
                radius_md: "10px".to_string(),
                font_sans: DEFAULT_FONT_SANS.to_string(),
                font_mono: DEFAULT_FONT_MONO.to_string(),
                background_image: Some(
                    "radial-gradient(circle at 18% 20%, rgba(99, 102, 241, 0.34), transparent 48%), radial-gradient(circle at 82% 78%, rgba(45, 212, 191, 0.24), transparent 50%), linear-gradient(135deg, #0b0f1a 0%, #111827 55%, #0c1424 100%)".into(),
                ),
                glass_mode: true,
                glass_blur: 18,
                surface_opacity: 72,
                bg_overlay_opacity: 40,
            },
        },
    ]
}

/// Sanitizes an arbitrary theme identifier into lowercase `[a-z0-9-]`,
/// collapsing separators and falling back to `"custom-theme"` when empty.
pub fn sanitize_theme_id(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    let mut prev_dash = false;

    for ch in raw.trim().chars() {
        let lower = ch.to_ascii_lowercase();
        if lower.is_ascii_lowercase() || lower.is_ascii_digit() {
            out.push(lower);
            prev_dash = false;
        } else if (lower == '-' || lower == '_' || lower.is_whitespace())
            && !out.is_empty()
            && !prev_dash
        {
            out.push('-');
            prev_dash = true;
        }
    }

    let trimmed = out.trim_matches('-');
    if trimmed.is_empty() {
        "custom-theme".to_string()
    } else {
        trimmed.to_string()
    }
}

/// Creates `<home>/themes` and writes each built-in theme to `<id>.toml`
/// only when that file does not already exist (never overwrites user edits).
/// Returns the number of newly written starter theme files.
pub fn init_starter_themes(home: &Path) -> Result<usize> {
    let themes_dir = home.join("themes");
    fs::create_dir_all(&themes_dir)
        .with_context(|| format!("failed to create themes directory {}", themes_dir.display()))?;

    let mut written = 0usize;
    for theme in builtin_themes() {
        let id = sanitize_theme_id(&theme.id);
        let path = themes_dir.join(format!("{id}.toml"));
        if path.exists() {
            continue;
        }

        let toml_text = toml::to_string_pretty(&theme)
            .with_context(|| format!("failed to serialize starter theme '{id}'"))?;
        fs::write(&path, toml_text)
            .with_context(|| format!("failed to write starter theme {}", path.display()))?;
        written += 1;
    }

    Ok(written)
}

/// Loads built-in themes merged with all `.toml` theme files from `themes_dir`, sorted by `name`.
///
/// A file whose `id` matches a built-in replaces it (user edits win). Built-ins without a
/// file are still listed, so themes added in newer versions (e.g. Frosted Aurora) show up
/// for people whose `themes/` folder was created before those themes existed.
pub fn load_all_themes(themes_dir: &Path) -> Result<Vec<ThemeDefinition>> {
    if !themes_dir.exists() {
        return Ok(builtin_themes());
    }

    let mut themes = Vec::new();
    let entries = fs::read_dir(themes_dir)
        .with_context(|| format!("failed to read themes directory {}", themes_dir.display()))?;

    for entry in entries {
        let entry = entry.with_context(|| {
            format!(
                "failed to read entry in themes directory {}",
                themes_dir.display()
            )
        })?;
        let path = entry.path();
        let is_toml = path
            .extension()
            .and_then(|ext| ext.to_str())
            .map(|ext| ext.eq_ignore_ascii_case("toml"))
            .unwrap_or(false);
        if !is_toml || !path.is_file() {
            continue;
        }

        let raw = fs::read_to_string(&path)
            .with_context(|| format!("failed to read theme file {}", path.display()))?;
        let theme: ThemeDefinition = toml::from_str(&raw)
            .with_context(|| format!("failed to parse theme TOML in {}", path.display()))?;
        themes.push(theme);
    }

    for builtin in builtin_themes() {
        if !themes.iter().any(|t| t.id == builtin.id) {
            themes.push(builtin);
        }
    }

    themes.sort_by(|a, b| {
        a.name
            .to_lowercase()
            .cmp(&b.name.to_lowercase())
            .then_with(|| a.id.cmp(&b.id))
    });
    Ok(themes)
}

/// Saves a theme definition as pretty TOML at `<themes_dir>/<sanitized_id>.toml`.
pub fn save_theme(themes_dir: &Path, theme: &ThemeDefinition) -> Result<PathBuf> {
    fs::create_dir_all(themes_dir)
        .with_context(|| format!("failed to create themes directory {}", themes_dir.display()))?;

    let id = sanitize_theme_id(&theme.id);
    let mut normalized = theme.clone();
    normalized.id = id.clone();

    let path = themes_dir.join(format!("{id}.toml"));
    let toml_text = toml::to_string_pretty(&normalized)
        .with_context(|| format!("failed to serialize theme '{id}'"))?;
    fs::write(&path, toml_text)
        .with_context(|| format!("failed to write theme file {}", path.display()))?;

    Ok(path)
}

/// Deletes `<themes_dir>/<sanitized_id>.toml` if it exists.
/// Returns `true` if a file was removed, or `false` if it did not exist.
pub fn delete_theme(themes_dir: &Path, id: &str) -> Result<bool> {
    let sanitized = sanitize_theme_id(id);
    let path = themes_dir.join(format!("{sanitized}.toml"));
    if !path.exists() {
        return Ok(false);
    }

    fs::remove_file(&path)
        .with_context(|| format!("failed to delete theme file {}", path.display()))?;
    Ok(true)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{SystemTime, UNIX_EPOCH};

    fn temp_dir(tag: &str) -> PathBuf {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        std::env::temp_dir().join(format!("omegaz-themes-test-{tag}-{nanos}"))
    }

    #[test]
    fn sanitize_theme_id_normalizes_and_falls_back() {
        assert_eq!(sanitize_theme_id("Obsidian Dark"), "obsidian-dark");
        assert_eq!(
            sanitize_theme_id("  My_Custom--Theme 2! "),
            "my-custom-theme-2"
        );
        assert_eq!(sanitize_theme_id("///---"), "custom-theme");
        assert_eq!(sanitize_theme_id(""), "custom-theme");
    }

    #[test]
    fn init_starter_themes_writes_once_and_preserves_user_edits() {
        let home = temp_dir("init");
        let written_first = init_starter_themes(&home).expect("first init should succeed");
        assert_eq!(written_first, 6);

        let obsidian_path = home.join("themes").join("obsidian-dark.toml");
        assert!(obsidian_path.exists());

        let edited_marker = "# user custom comment\n";
        let existing = fs::read_to_string(&obsidian_path).unwrap();
        fs::write(&obsidian_path, format!("{edited_marker}{existing}")).unwrap();

        let written_second = init_starter_themes(&home).expect("second init should succeed");
        assert_eq!(written_second, 0);

        let after = fs::read_to_string(&obsidian_path).unwrap();
        assert!(after.starts_with(edited_marker));

        let _ = fs::remove_dir_all(&home);
    }

    #[test]
    fn load_all_themes_falls_back_to_builtins_and_sorts_loaded_files() {
        let missing = temp_dir("missing").join("themes");
        let fallback = load_all_themes(&missing).expect("missing dir should fall back");
        assert_eq!(fallback.len(), 6);
        assert_eq!(fallback[0].id, DEFAULT_THEME_ID);

        let empty_dir = temp_dir("empty");
        fs::create_dir_all(&empty_dir).unwrap();
        let fallback_empty = load_all_themes(&empty_dir).expect("empty dir should fall back");
        assert_eq!(fallback_empty.len(), 6);

        let home = temp_dir("sorted");
        init_starter_themes(&home).unwrap();
        let loaded = load_all_themes(&home.join("themes")).expect("load should succeed");
        assert_eq!(loaded.len(), 6);
        let names: Vec<&str> = loaded.iter().map(|t| t.name.as_str()).collect();
        assert_eq!(
            names,
            vec![
                "Forest Sage",
                "Frosted Aurora",
                "Midnight Indigo",
                "Obsidian Dark",
                "Paper Light",
                "Warm Espresso",
            ]
        );

        let _ = fs::remove_dir_all(&empty_dir);
        let _ = fs::remove_dir_all(&home);
    }

    #[test]
    fn load_all_themes_adds_builtins_missing_from_an_older_themes_dir() {
        let home = temp_dir("older-dir");
        let themes_dir = home.join("themes");
        fs::create_dir_all(&themes_dir).unwrap();

        // a themes/ folder from an older version: one edited built-in, no Frosted Aurora
        let mut edited = builtin_themes()
            .into_iter()
            .find(|t| t.id == DEFAULT_THEME_ID)
            .unwrap();
        edited.tokens.accent = "#ff00aa".to_string();
        save_theme(&themes_dir, &edited).unwrap();

        let loaded = load_all_themes(&themes_dir).unwrap();
        assert_eq!(loaded.len(), builtin_themes().len());
        let obsidian = loaded.iter().find(|t| t.id == DEFAULT_THEME_ID).unwrap();
        assert_eq!(obsidian.tokens.accent, "#ff00aa", "file overrides built-in");
        let aurora = loaded.iter().find(|t| t.id == "frosted-aurora").unwrap();
        assert!(aurora.tokens.glass_mode);

        let _ = fs::remove_dir_all(&home);
    }

    #[test]
    fn save_theme_and_delete_theme_roundtrip() {
        let themes_dir = temp_dir("save-delete").join("themes");
        let mut custom = builtin_themes().into_iter().next().unwrap();
        custom.id = "My Custom Theme!".to_string();
        custom.name = "My Custom Theme".to_string();
        custom.description = "Custom accent override".to_string();
        custom.tokens.accent = "#f472b6".to_string();

        let saved_path = save_theme(&themes_dir, &custom).expect("save_theme should succeed");
        assert_eq!(
            saved_path.file_name().and_then(|s| s.to_str()),
            Some("my-custom-theme.toml")
        );
        assert!(saved_path.exists());

        let loaded = load_all_themes(&themes_dir).expect("load_all_themes should succeed");
        assert_eq!(
            loaded.len(),
            builtin_themes().len() + 1,
            "custom + built-ins"
        );
        let saved = loaded.iter().find(|t| t.id == "my-custom-theme").unwrap();
        assert_eq!(saved.tokens.accent, "#f472b6");

        let deleted =
            delete_theme(&themes_dir, "My Custom Theme!").expect("delete_theme should succeed");
        assert!(deleted);
        assert!(!saved_path.exists());

        let deleted_again = delete_theme(&themes_dir, "my-custom-theme")
            .expect("second delete_theme should succeed");
        assert!(!deleted_again);

        let _ = fs::remove_dir_all(themes_dir.parent().unwrap());
    }

    #[test]
    fn legacy_theme_toml_deserializes_with_glass_defaults() {
        let legacy_toml = r##"
id = "legacy-dark"
name = "Legacy Dark"
mode = "dark"
description = "Older theme file without glass or background fields."

[tokens]
bg_app = "#111214"
bg_sidebar = "#16181c"
bg_surface = "#1c1f24"
bg_input = "#14161a"
bg_hover = "#252930"
text_primary = "#f3f4f6"
text_secondary = "#b4bac4"
text_muted = "#7d8590"
border_subtle = "rgba(255, 255, 255, 0.07)"
border_default = "rgba(255, 255, 255, 0.14)"
accent = "#60a5fa"
accent_soft = "rgba(96, 165, 250, 0.14)"
accent_border = "rgba(96, 165, 250, 0.35)"
radius_sm = "6px"
radius_md = "10px"
font_sans = "Inter, sans-serif"
font_mono = "JetBrains Mono, monospace"
"##;

        let parsed: ThemeDefinition =
            toml::from_str(legacy_toml).expect("legacy theme TOML should deserialize");
        assert_eq!(parsed.id, "legacy-dark");
        assert_eq!(parsed.tokens.background_image, None);
        assert!(!parsed.tokens.glass_mode);
        assert_eq!(parsed.tokens.glass_blur, 16);
        assert_eq!(parsed.tokens.surface_opacity, 78);
        assert_eq!(parsed.tokens.bg_overlay_opacity, 55);
    }

    #[test]
    fn glass_theme_roundtrip_preserves_background_and_glass_tokens() {
        let aurora = builtin_themes()
            .into_iter()
            .find(|t| t.id == "frosted-aurora")
            .expect("frosted-aurora starter theme should exist");
        assert!(aurora.tokens.glass_mode);
        assert!(aurora.tokens.background_image.is_some());
        assert_eq!(aurora.tokens.glass_blur, 18);
        assert_eq!(aurora.tokens.surface_opacity, 72);
        assert_eq!(aurora.tokens.bg_overlay_opacity, 40);

        let serialized = toml::to_string_pretty(&aurora).expect("serialize should succeed");
        let parsed: ThemeDefinition =
            toml::from_str(&serialized).expect("deserialize should succeed");
        assert_eq!(parsed, aurora);
    }
}
