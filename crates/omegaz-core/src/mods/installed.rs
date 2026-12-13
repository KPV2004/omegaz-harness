//! สถานะของ Mod ที่ผู้ใช้จัดการ: `~/.omegaz/mods/installed.toml`
//!
//! ```toml
//! [mods."kpv.sql-helper"]
//! source = "link"
//! path = "/Users/me/dev/sql-helper"
//! enabled = true
//! profiles = ["personal", "study"]   # ว่าง = ทุก profile
//! ```
//!
//! mod ที่อยู่ใน `~/.omegaz/mods/<dir>` (source = "local") ไม่ต้องมี entry —
//! entry จะถูกสร้างเมื่อผู้ใช้เปลี่ยนสถานะ (disable / จำกัด profile) เท่านั้น

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};

use super::default_true;

pub const INSTALLED_FILE: &str = "installed.toml";

/// ที่มาของ mod
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ModSource {
    /// โฟลเดอร์ใน `~/.omegaz/mods/`
    Local,
    /// โฟลเดอร์ภายนอกที่ link ไว้ด้วย `omegaz mod link` (dev mode)
    Link,
    /// ติดตั้งจาก git ด้วย `omegaz mod install owner/repo` (เก็บใน mods/store/)
    Github,
}

impl std::fmt::Display for ModSource {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            ModSource::Local => "local",
            ModSource::Link => "link",
            ModSource::Github => "github",
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct InstalledEntry {
    pub source: ModSource,
    /// พาธโฟลเดอร์ (จำเป็นสำหรับ `link`)
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub path: Option<PathBuf>,
    #[serde(default = "default_true")]
    pub enabled: bool,
    /// profile ที่อนุญาตให้ใช้ (ว่าง = ทุก profile)
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub profiles: Vec<String>,

    // ---- เฉพาะ source = "github" ----
    /// `owner/repo`
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub repo: Option<String>,
    /// โฟลเดอร์ย่อยใน repo ที่มี manifest (ว่าง = root)
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub subdir: Option<String>,
    /// ref ที่ผู้ใช้ขอตอน install (branch/tag/SHA) — `update` จะ fetch ref นี้ซ้ำ
    #[serde(rename = "ref", default, skip_serializing_if = "Option::is_none")]
    pub git_ref: Option<String>,
    /// commit ที่ติดตั้งอยู่จริง
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub commit: Option<String>,
    /// tool ที่ผู้ใช้อนุญาตให้รันโดยไม่ต้องถาม (mod จาก git ต้องถามทุกครั้งโดยค่าเริ่มต้น)
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub granted_tools: Vec<String>,

    // ---- source = "local" / "link" ----
    /// tool ที่ผู้ใช้สั่งให้ถามก่อนเสมอ แม้ manifest จะบอก `require_approval = false`
    /// (โฟลเดอร์ที่ link มาอาจเป็นโค้ดของคนอื่น)
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub asked_tools: Vec<String>,
}

impl InstalledEntry {
    pub fn local() -> Self {
        Self {
            source: ModSource::Local,
            path: None,
            enabled: true,
            profiles: Vec::new(),
            repo: None,
            subdir: None,
            git_ref: None,
            commit: None,
            granted_tools: Vec::new(),
            asked_tools: Vec::new(),
        }
    }

    pub fn allows_profile(&self, profile: &str) -> bool {
        self.profiles.is_empty() || self.profiles.iter().any(|p| p == profile)
    }

    /// entry ของ local mod ที่เป็นค่าเริ่มต้นทั้งหมด ไม่จำเป็นต้องเขียนลงไฟล์
    fn is_default_local(&self) -> bool {
        *self == Self::local()
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct InstalledMods {
    #[serde(default)]
    pub mods: BTreeMap<String, InstalledEntry>,
}

impl InstalledMods {
    pub fn path(home: &Path) -> PathBuf {
        home.join("mods").join(INSTALLED_FILE)
    }

    /// โหลด installed.toml (ไม่มีไฟล์ = ว่าง)
    pub fn load(home: &Path) -> Result<Self> {
        let path = Self::path(home);
        if !path.exists() {
            return Ok(Self::default());
        }
        let raw =
            fs::read_to_string(&path).with_context(|| format!("อ่านไฟล์ {} ไม่ได้", path.display()))?;
        toml::from_str(&raw).with_context(|| format!("รูปแบบ {} ไม่ถูกต้อง", path.display()))
    }

    /// บันทึกแบบ atomic (เขียนไฟล์ชั่วคราวแล้ว rename)
    pub fn save(&mut self, home: &Path) -> Result<()> {
        self.mods
            .retain(|_, e| !(e.source == ModSource::Local && e.is_default_local()));

        let path = Self::path(home);
        if let Some(dir) = path.parent() {
            fs::create_dir_all(dir)
                .with_context(|| format!("สร้างโฟลเดอร์ {} ไม่ได้", dir.display()))?;
        }
        let body = toml::to_string_pretty(self).context("แปลง installed.toml ไม่สำเร็จ")?;
        let content = format!("# จัดการโดย omegaZ — แก้ด้วย `omegaz mod ...` จะปลอดภัยกว่า\n{body}");
        let tmp = path.with_extension("toml.tmp");
        fs::write(&tmp, content).with_context(|| format!("เขียนไฟล์ {} ไม่ได้", tmp.display()))?;
        fs::rename(&tmp, &path).with_context(|| format!("บันทึกไฟล์ {} ไม่ได้", path.display()))?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn roundtrip_and_default_local_entries_are_pruned() {
        let home = crate::mods::registry::tests::temp_home("installed-roundtrip");
        let mut state = InstalledMods::default();
        state.mods.insert("a".into(), InstalledEntry::local());
        state.mods.insert(
            "b".into(),
            InstalledEntry {
                enabled: false,
                ..InstalledEntry::local()
            },
        );
        state.mods.insert(
            "c".into(),
            InstalledEntry {
                source: ModSource::Link,
                path: Some("/x/c".into()),
                profiles: vec!["study".into()],
                ..InstalledEntry::local()
            },
        );
        state.save(&home).unwrap();

        let loaded = InstalledMods::load(&home).unwrap();
        assert!(
            !loaded.mods.contains_key("a"),
            "default local entry should be pruned"
        );
        assert!(!loaded.mods["b"].enabled);
        assert_eq!(loaded.mods["c"].source, ModSource::Link);
        assert!(loaded.mods["c"].allows_profile("study"));
        assert!(!loaded.mods["c"].allows_profile("company"));

        let _ = fs::remove_dir_all(&home);
    }

    #[test]
    fn missing_file_loads_empty() {
        let home = crate::mods::registry::tests::temp_home("installed-missing");
        assert!(InstalledMods::load(&home).unwrap().mods.is_empty());
    }
}
