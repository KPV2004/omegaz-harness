//! การ parse, เติมค่า และตรวจสอบ manifest ของ Mod (`omegaz-mod.toml` / `mod.toml`)

use std::collections::HashSet;
use std::path::Path;

use anyhow::{Result, bail};
use serde::Deserialize;

use super::{ModManifest, ModToolSpec, default_true};

/// แพลตฟอร์มที่รู้จัก (ตรงกับ `std::env::consts::OS`)
pub const KNOWN_PLATFORMS: &[&str] = &["macos", "linux", "windows"];

/// `command` ใน [[tools]] เป็นได้ทั้ง string เดี่ยว หรือ argv array แบบ herdr
#[derive(Debug, Deserialize)]
#[serde(untagged)]
pub(crate) enum CommandField {
    Program(String),
    Argv(Vec<String>),
}

/// รูปแบบดิบของ [[tools]] ก่อนแปลงเป็น [`ModToolSpec`]
#[derive(Debug, Deserialize)]
pub(crate) struct RawToolSpec {
    #[serde(alias = "id")]
    name: String,
    description: String,
    command: CommandField,
    #[serde(default)]
    args: Vec<String>,
    #[serde(default = "default_true")]
    require_approval: bool,
}

impl TryFrom<RawToolSpec> for ModToolSpec {
    type Error = String;

    fn try_from(raw: RawToolSpec) -> Result<Self, Self::Error> {
        let (command, args) = match raw.command {
            CommandField::Program(program) => (program, raw.args),
            CommandField::Argv(argv) => {
                if !raw.args.is_empty() {
                    return Err(format!(
                        "tool '{}': ใช้ `command` แบบ array แล้ว ห้ามใส่ `args` ซ้ำ",
                        raw.name
                    ));
                }
                let mut iter = argv.into_iter();
                let Some(program) = iter.next() else {
                    return Err(format!("tool '{}': `command` ต้องไม่ว่าง", raw.name));
                };
                (program, iter.collect())
            }
        };
        if command.trim().is_empty() {
            return Err(format!("tool '{}': `command` ต้องไม่ว่าง", raw.name));
        }
        Ok(ModToolSpec {
            name: raw.name,
            description: raw.description,
            command,
            args,
            require_approval: raw.require_approval,
        })
    }
}

/// เติมค่าที่ขาดหลัง parse:
/// - `id` ว่าง → ใช้ `name`
/// - `command` ที่ขึ้นต้นด้วย `./` หรือ `../` → อ้างอิงจากโฟลเดอร์ของ mod
pub fn normalize(manifest: &mut ModManifest, mod_dir: &Path) {
    if manifest.id.trim().is_empty() {
        manifest.id = manifest.name.clone();
    }
    for tool in &mut manifest.tools {
        if let Some(rel) = tool
            .command
            .strip_prefix("./")
            .or_else(|| tool.command.strip_prefix(".\\"))
        {
            tool.command = mod_dir.join(rel).display().to_string();
        } else if tool.command.starts_with("../") || tool.command.starts_with("..\\") {
            tool.command = mod_dir.join(&tool.command).display().to_string();
        }
    }
}

/// ตรวจ manifest ที่ผ่าน [`normalize`] แล้ว — error = โหลดไม่ได้
pub fn validate(manifest: &ModManifest) -> Result<()> {
    // id ถูกใช้เป็นชื่อโฟลเดอร์ใน mods/store/ — ห้ามขึ้นต้นด้วยจุด (กัน "." / "..")
    if !is_valid_id(&manifest.id, true) || manifest.id.starts_with('.') {
        bail!(
            "id '{}' ไม่ถูกต้อง (ใช้ได้เฉพาะ A-Z a-z 0-9 . : _ -)",
            manifest.id
        );
    }
    if manifest.name.trim().is_empty() {
        bail!("`name` ต้องไม่ว่าง");
    }

    let mut seen = HashSet::new();
    for tool in &manifest.tools {
        if !is_valid_id(&tool.name, false) {
            bail!(
                "ชื่อ tool '{}' ไม่ถูกต้อง (ใช้ได้เฉพาะ A-Z a-z 0-9 : _ - ห้ามมีจุด)",
                tool.name
            );
        }
        if !seen.insert(tool.name.as_str()) {
            bail!("ชื่อ tool '{}' ซ้ำกัน", tool.name);
        }
    }

    for step in &manifest.build {
        if step.command.first().is_none_or(|p| p.trim().is_empty()) {
            bail!("[[build]] `command` ต้องไม่ว่าง");
        }
    }

    if let Some(min) = manifest.min_omegaz_version.as_deref() {
        let current = env!("CARGO_PKG_VERSION");
        match version_at_least(current, min) {
            Some(true) => {}
            Some(false) => bail!("ต้องใช้ omegaZ >= {min} (เวอร์ชันปัจจุบัน {current})"),
            None => bail!("`min_omegaz_version` '{min}' ไม่ใช่เวอร์ชันแบบ x.y.z"),
        }
    }

    Ok(())
}

/// mod ประกาศ `platforms` ไว้ แต่ไม่รวมแพลตฟอร์มปัจจุบัน
pub fn unsupported_on_current_os(manifest: &ModManifest) -> bool {
    !manifest.platforms.is_empty() && !manifest.platforms.iter().any(|p| p == std::env::consts::OS)
}

/// คำเตือนที่ไม่ถึงขั้นห้ามโหลด (เช่น แพลตฟอร์มไม่ตรง)
pub fn warnings(manifest: &ModManifest) -> Vec<String> {
    let mut out = Vec::new();
    for p in &manifest.platforms {
        if !KNOWN_PLATFORMS.contains(&p.as_str()) {
            out.push(format!("ไม่รู้จักแพลตฟอร์ม '{p}'"));
        }
    }
    let os = std::env::consts::OS;
    if !manifest.platforms.is_empty() && !manifest.platforms.iter().any(|p| p == os) {
        out.push(format!(
            "mod ไม่ได้ประกาศว่ารองรับ '{os}' (platforms = {:?})",
            manifest.platforms
        ));
    }
    out
}

/// id ของ mod: A-Z a-z 0-9 . : _ -   |   id ของ tool: แบบเดียวกันแต่ห้ามมีจุด
fn is_valid_id(id: &str, allow_dot: bool) -> bool {
    !id.is_empty()
        && id.chars().all(|c| {
            c.is_ascii_alphanumeric() || matches!(c, ':' | '_' | '-') || (allow_dot && c == '.')
        })
}

/// เปรียบเทียบเวอร์ชันแบบ x.y.z (ตัด pre-release/build ทิ้ง) — `None` ถ้า parse ไม่ได้
pub fn version_at_least(current: &str, required: &str) -> Option<bool> {
    Some(parse_version(current)? >= parse_version(required)?)
}

fn parse_version(v: &str) -> Option<(u64, u64, u64)> {
    let core = v.trim().trim_start_matches('v');
    let core = core.split(['-', '+']).next()?;
    let mut parts = core.split('.');
    let major = parts.next()?.parse().ok()?;
    let minor = parts.next().map_or(Some(0), |p| p.parse().ok())?;
    let patch = parts.next().map_or(Some(0), |p| p.parse().ok())?;
    if parts.next().is_some() {
        return None;
    }
    Some((major, minor, patch))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(raw: &str) -> Result<ModManifest, toml::de::Error> {
        toml::from_str(raw)
    }

    #[test]
    fn argv_command_splits_into_command_and_args() {
        let m = parse(
            r#"
id = "kpv.sql"
name = "SQL"
version = "0.1.0"
description = "d"

[[tools]]
id = "explain"
description = "Explain"
command = ["sqlh", "explain", "--json"]
"#,
        )
        .unwrap();
        let t = &m.tools[0];
        assert_eq!(t.name, "explain");
        assert_eq!(t.command, "sqlh");
        assert_eq!(t.args, vec!["explain", "--json"]);
        assert!(t.require_approval);
    }

    #[test]
    fn argv_command_with_args_is_rejected() {
        let err = parse(
            r#"
name = "x"
version = "0.1.0"
description = "d"
[[tools]]
name = "t"
description = "d"
command = ["a", "b"]
args = ["c"]
"#,
        )
        .unwrap_err();
        assert!(err.to_string().contains("ห้ามใส่ `args` ซ้ำ"));
    }

    #[test]
    fn empty_argv_is_rejected() {
        let err = parse(
            r#"
name = "x"
version = "0.1.0"
description = "d"
[[tools]]
name = "t"
description = "d"
command = []
"#,
        )
        .unwrap_err();
        assert!(err.to_string().contains("ต้องไม่ว่าง"));
    }

    #[test]
    fn normalize_fills_id_and_resolves_relative_commands() {
        let mut m = parse(
            r#"
name = "coder"
version = "0.1.0"
description = "d"
[[tools]]
name = "a"
description = "d"
command = "./bin/run.sh"
[[tools]]
name = "b"
description = "d"
command = "git"
"#,
        )
        .unwrap();
        normalize(&mut m, Path::new("/mods/coder"));
        assert_eq!(m.id, "coder");
        assert_eq!(m.tools[0].command, "/mods/coder/bin/run.sh");
        assert_eq!(m.tools[1].command, "git");
    }

    #[test]
    fn validate_rejects_bad_ids_duplicates_and_new_min_version() {
        let base = || {
            let mut m = parse(
                r#"
id = "kpv.ok"
name = "ok"
version = "0.1.0"
description = "d"
[[tools]]
name = "t1"
description = "d"
command = "x"
"#,
            )
            .unwrap();
            normalize(&mut m, Path::new("/tmp"));
            m
        };
        assert!(validate(&base()).is_ok());

        let mut m = base();
        m.id = "bad id!".into();
        assert!(validate(&m).is_err());

        let mut m = base();
        m.tools[0].name = "has.dot".into();
        assert!(validate(&m).is_err());

        let mut m = base();
        let dup = m.tools[0].clone();
        m.tools.push(dup);
        assert!(validate(&m).unwrap_err().to_string().contains("ซ้ำ"));

        let mut m = base();
        m.min_omegaz_version = Some("999.0.0".into());
        assert!(validate(&m).is_err());

        let mut m = base();
        m.min_omegaz_version = Some("0.0.1".into());
        assert!(validate(&m).is_ok());

        let mut m = base();
        m.min_omegaz_version = Some("latest".into());
        assert!(validate(&m).is_err());
    }

    #[test]
    fn warnings_flag_unsupported_platform() {
        let mut m = parse("name='x'\nversion='0.1.0'\ndescription='d'\n").unwrap();
        assert!(warnings(&m).is_empty());
        m.platforms = vec!["plan9".into()];
        let w = warnings(&m);
        assert!(w.iter().any(|s| s.contains("plan9")));
        assert!(w.iter().any(|s| s.contains(std::env::consts::OS)));
    }

    #[test]
    fn version_compare() {
        assert_eq!(version_at_least("0.1.0", "0.1.0"), Some(true));
        assert_eq!(version_at_least("0.2.0", "0.1.9"), Some(true));
        assert_eq!(version_at_least("0.1.0", "0.2"), Some(false));
        assert_eq!(version_at_least("1.0.0-beta", "v1"), Some(true));
        assert_eq!(version_at_least("1.0.0", "1.0.0.0"), None);
    }
}
