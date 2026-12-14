//! รวม mod จากทุกแหล่ง (local + link) แล้วใช้สถานะจาก installed.toml
//!
//! - [`discover_mods`]       ดูทุก mod พร้อมสถานะ (ใช้กับหน้า list / UI)
//! - [`load_available_mods`] เฉพาะ mod ที่เปิดอยู่และอนุญาตใน profile นี้
//! - [`load_active_mod`]     โหลด mod ตัวเดียวสำหรับใช้งาน พร้อม error ที่บอกเหตุผลชัดเจน

use std::fs;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail};

use super::installed::{InstalledEntry, InstalledMods};
use super::{LoadedMod, load_single_mod, manifest, manifest_path};

pub use super::installed::ModSource;

/// mod 1 ตัวพร้อมสถานะการติดตั้ง
#[derive(Debug, Clone)]
pub struct ModEntry {
    pub loaded: LoadedMod,
    pub source: ModSource,
    pub enabled: bool,
    /// profile ที่อนุญาต (ว่าง = ทุก profile)
    pub profiles: Vec<String>,
    pub warnings: Vec<String>,
}

impl ModEntry {
    pub fn id(&self) -> &str {
        &self.loaded.manifest.id
    }

    fn matches(&self, key: &str) -> bool {
        self.loaded.manifest.id == key || self.loaded.manifest.name == key
    }

    /// เปิดอยู่และอนุญาตใน profile นี้ (`None` = ไม่สน profile)
    pub fn available_for(&self, profile: Option<&str>) -> bool {
        self.enabled
            && profile
                .is_none_or(|p| self.profiles.is_empty() || self.profiles.iter().any(|x| x == p))
    }
}

/// mod ที่โหลดไม่สำเร็จ (ไม่ทำให้ mod ตัวอื่นพังไปด้วย)
#[derive(Debug, Clone)]
pub struct ModLoadError {
    pub path: PathBuf,
    pub message: String,
}

#[derive(Debug, Clone, Default)]
pub struct Discovery {
    pub mods: Vec<ModEntry>,
    pub errors: Vec<ModLoadError>,
}

impl Discovery {
    pub fn find(&self, key: &str) -> Option<&ModEntry> {
        self.mods
            .iter()
            .find(|m| m.id() == key)
            .or_else(|| self.mods.iter().find(|m| m.matches(key)))
    }
}

/// สแกน `~/.omegaz/mods/` + mod ที่ link ไว้ แล้วผูกสถานะจาก installed.toml
pub fn discover_mods(home: &Path) -> Result<Discovery> {
    let state = InstalledMods::load(home)?;
    let mut out = Discovery::default();

    let mods_dir = home.join("mods");
    if mods_dir.is_dir() {
        let mut dirs: Vec<PathBuf> = fs::read_dir(&mods_dir)
            .with_context(|| format!("อ่านโฟลเดอร์ {} ไม่ได้", mods_dir.display()))?
            .filter_map(|e| e.ok().map(|e| e.path()))
            .filter(|p| p.is_dir() && manifest_path(p).is_some())
            .collect();
        dirs.sort();

        for dir in dirs {
            match load_single_mod(&dir) {
                Ok(loaded) => {
                    let entry = state
                        .mods
                        .get(&loaded.manifest.id)
                        .filter(|e| e.source == ModSource::Local)
                        .cloned()
                        .unwrap_or_else(InstalledEntry::local);
                    push_entry(&mut out, loaded, &entry, dir);
                }
                Err(err) => out.errors.push(ModLoadError {
                    path: dir,
                    message: format!("{err:#}"),
                }),
            }
        }
    }

    // mod ที่อยู่นอก mods/<dir>: link (dev) และ github (mods/store/...)
    for (id, entry) in &state.mods {
        if entry.source == ModSource::Local {
            continue;
        }
        let Some(path) = entry.path.clone() else {
            out.errors.push(ModLoadError {
                path: InstalledMods::path(home),
                message: format!("{} '{id}' ไม่มี path", entry.source),
            });
            continue;
        };
        match load_single_mod(&path) {
            Ok(loaded) if loaded.manifest.id != *id => out.errors.push(ModLoadError {
                path,
                message: format!(
                    "id ใน manifest เปลี่ยนจาก '{id}' เป็น '{}' — ลบ entry เดิมแล้วติดตั้ง/link ใหม่",
                    loaded.manifest.id
                ),
            }),
            Ok(loaded) => push_entry(&mut out, loaded, entry, path),
            Err(err) => out.errors.push(ModLoadError {
                path,
                message: format!("{err:#}"),
            }),
        }
    }

    out.mods
        .sort_by(|a, b| a.loaded.manifest.name.cmp(&b.loaded.manifest.name));
    Ok(out)
}

fn push_entry(out: &mut Discovery, mut loaded: LoadedMod, entry: &InstalledEntry, path: PathBuf) {
    if let Some(existing) = out.mods.iter().find(|m| m.id() == loaded.manifest.id) {
        out.errors.push(ModLoadError {
            path,
            message: format!(
                "id '{}' ซ้ำกับ mod ที่ {} — ข้ามตัวนี้",
                loaded.manifest.id,
                existing.loaded.root_dir.display()
            ),
        });
        return;
    }
    enforce_tool_approval(&mut loaded, entry);
    let warnings = manifest::warnings(&loaded.manifest);
    out.mods.push(ModEntry {
        loaded,
        source: entry.source,
        enabled: entry.enabled,
        profiles: entry.profiles.clone(),
        warnings,
    });
}

/// mod จาก git: ไม่เชื่อ `require_approval = false` ใน manifest —
/// tool จะรันได้โดยไม่ถามก็ต่อเมื่อผู้ใช้ `omegaz mod trust` ไว้เท่านั้น
///
/// บังคับตรงนี้ (ตอนโหลด) เพื่อให้ทุกเส้นทาง — CLI, REPL, Desktop, agent loop — ได้ผลเหมือนกัน
fn enforce_tool_approval(loaded: &mut LoadedMod, entry: &InstalledEntry) {
    if entry.source != ModSource::Github {
        // local / link: the manifest decides, but the user can force "ask first"
        for tool in &mut loaded.manifest.tools {
            if entry.asked_tools.iter().any(|a| a == &tool.name) {
                tool.require_approval = true;
            }
        }
        return;
    }
    for tool in &mut loaded.manifest.tools {
        tool.require_approval = !entry.granted_tools.iter().any(|g| g == &tool.name);
    }
}

fn log_errors(discovery: &Discovery) {
    for e in &discovery.errors {
        tracing::warn!(path = %e.path.display(), "โหลด mod ไม่สำเร็จ: {}", e.message);
    }
}

/// mod ที่เปิดอยู่และใช้ได้ใน `profile` (`None` = ไม่กรอง profile)
pub fn load_available_mods(home: &Path, profile: Option<&str>) -> Result<Vec<LoadedMod>> {
    let discovery = discover_mods(home)?;
    log_errors(&discovery);
    Ok(discovery
        .mods
        .into_iter()
        .filter(|m| m.available_for(profile))
        .map(|m| m.loaded)
        .collect())
}

/// โหลด mod ตัวเดียว (ด้วย id หรือ name) สำหรับใช้งานจริง
pub fn load_active_mod(home: &Path, profile: Option<&str>, key: &str) -> Result<LoadedMod> {
    let discovery = discover_mods(home)?;
    log_errors(&discovery);
    let Some(entry) = discovery.find(key) else {
        bail!("ไม่พบ mod '{key}' — ดูรายการด้วย `omegaz mod list`");
    };
    if !entry.enabled {
        bail!(
            "mod '{key}' ถูกปิดอยู่ — เปิดด้วย `omegaz mod enable {}`",
            entry.id()
        );
    }
    if !entry.available_for(profile) {
        bail!(
            "mod '{key}' ไม่ได้เปิดให้ใช้ใน profile '{}' (อนุญาต: {})",
            profile.unwrap_or_default(),
            entry.profiles.join(", ")
        );
    }
    Ok(entry.loaded.clone())
}

/// link โฟลเดอร์ mod ภายนอก (dev mode) — ไม่ copy ไฟล์ แก้แล้วเห็นผลทันที
pub fn link_mod(home: &Path, path: &Path, profiles: Vec<String>) -> Result<ModEntry> {
    let path = crate::platform::canonicalize_clean(path)
        .with_context(|| format!("ไม่พบโฟลเดอร์ {}", path.display()))?;
    let loaded = load_single_mod(&path)?;
    let id = loaded.manifest.id.clone();

    let discovery = discover_mods(home)?;
    if let Some(existing) = discovery.mods.iter().find(|m| m.id() == id) {
        let same_link = existing.source == ModSource::Link && existing.loaded.root_dir == path;
        if !same_link {
            bail!(
                "มี mod id '{id}' อยู่แล้ว ({}, {})",
                existing.source,
                existing.loaded.root_dir.display()
            );
        }
    }

    let mut state = InstalledMods::load(home)?;
    let enabled = state.mods.get(&id).is_none_or(|e| e.enabled);
    let entry = InstalledEntry {
        source: ModSource::Link,
        path: Some(path),
        enabled,
        profiles,
        ..InstalledEntry::local()
    };
    state.mods.insert(id.clone(), entry.clone());
    state.save(home)?;

    let warnings = manifest::warnings(&loaded.manifest);
    Ok(ModEntry {
        loaded,
        source: entry.source,
        enabled: entry.enabled,
        profiles: entry.profiles,
        warnings,
    })
}

/// ยกเลิก link (ไม่ลบไฟล์ในโฟลเดอร์ต้นทาง)
pub fn unlink_mod(home: &Path, key: &str) -> Result<String> {
    let mut state = InstalledMods::load(home)?;
    let (id, source) = match state.mods.get(key) {
        Some(e) => (key.to_string(), Some(e.source)),
        // ยอมให้อ้างด้วย name ได้ ถ้าโหลด mod นั้นได้ (link ที่พังต้องอ้างด้วย id)
        None => match discover_mods(home)?.find(key) {
            Some(m) => (m.id().to_string(), Some(m.source)),
            None => (key.to_string(), None),
        },
    };
    match source {
        Some(ModSource::Link) => {}
        Some(ModSource::Github) => {
            bail!("mod '{id}' ติดตั้งจาก git — ใช้ `omegaz mod uninstall {id}` แทน")
        }
        Some(_) => bail!("mod '{id}' ไม่ได้มาจาก link — ใช้ `omegaz mod disable {id}` แทน"),
        None => bail!("ไม่พบ mod ที่ link ไว้ชื่อ '{key}'"),
    }
    state.mods.remove(&id);
    state.save(home)?;
    Ok(id)
}

/// เปิด/ปิด mod และ (ถ้าระบุ) ตั้ง profile ที่อนุญาต — `Some(vec![])` = ทุก profile
pub fn set_mod_enabled(
    home: &Path,
    key: &str,
    enabled: bool,
    profiles: Option<Vec<String>>,
) -> Result<ModEntry> {
    let discovery = discover_mods(home)?;
    let Some(found) = discovery.find(key) else {
        bail!("ไม่พบ mod '{key}' — ดูรายการด้วย `omegaz mod list`");
    };
    let id = found.id().to_string();

    let mut state = InstalledMods::load(home)?;
    let entry = state.mods.entry(id).or_insert_with(InstalledEntry::local);
    entry.enabled = enabled;
    if let Some(p) = profiles {
        entry.profiles = p;
    }
    let (enabled, profiles) = (entry.enabled, entry.profiles.clone());
    state.save(home)?;

    let mut updated = found.clone();
    updated.enabled = enabled;
    updated.profiles = profiles;
    Ok(updated)
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    pub(crate) fn temp_home(tag: &str) -> PathBuf {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        // a counter too: macOS clocks have microsecond precision, so tests running in
        // parallel could get the same name and share (and break) one folder
        static SEQ: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
        let seq = SEQ.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let dir =
            std::env::temp_dir().join(format!("omegaz-{tag}-{}-{nanos}-{seq}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn write_mod(dir: &Path, file: &str, manifest: &str) {
        fs::create_dir_all(dir).unwrap();
        fs::write(dir.join(file), manifest).unwrap();
        fs::write(dir.join("system.md"), "# sys\n").unwrap();
    }

    fn setup() -> PathBuf {
        let home = temp_home("registry");
        write_mod(
            &home.join("mods/coder"),
            "mod.toml",
            "name='coder'\nversion='0.1.0'\ndescription='legacy'\n",
        );
        write_mod(
            &home.join("mods/tutor"),
            "omegaz-mod.toml",
            "id='kpv.tutor'\nname='tutor'\nversion='0.1.0'\ndescription='new'\n",
        );
        home
    }

    #[test]
    fn discovers_legacy_and_new_manifests() {
        let home = setup();
        let d = discover_mods(&home).unwrap();
        assert!(d.errors.is_empty(), "{:?}", d.errors);
        let ids: Vec<_> = d.mods.iter().map(|m| m.id()).collect();
        assert_eq!(ids, vec!["coder", "kpv.tutor"]);
        assert!(
            d.mods
                .iter()
                .all(|m| m.enabled && m.source == ModSource::Local)
        );
        assert!(d.find("tutor").is_some(), "lookup by name");
        let _ = fs::remove_dir_all(&home);
    }

    #[test]
    fn omegaz_mod_toml_takes_precedence_over_mod_toml() {
        let home = temp_home("precedence");
        let dir = home.join("mods/x");
        write_mod(
            &dir,
            "mod.toml",
            "name='old'\nversion='0.1.0'\ndescription='d'\n",
        );
        fs::write(
            dir.join("omegaz-mod.toml"),
            "name='new'\nversion='0.2.0'\ndescription='d'\n",
        )
        .unwrap();
        let d = discover_mods(&home).unwrap();
        assert_eq!(d.mods[0].loaded.manifest.name, "new");
        let _ = fs::remove_dir_all(&home);
    }

    #[test]
    fn broken_mod_does_not_hide_others() {
        let home = setup();
        write_mod(&home.join("mods/broken"), "mod.toml", "name = [oops");
        let d = discover_mods(&home).unwrap();
        assert_eq!(d.mods.len(), 2);
        assert_eq!(d.errors.len(), 1);
        assert!(d.errors[0].path.ends_with("broken"));
        let _ = fs::remove_dir_all(&home);
    }

    #[test]
    fn disable_and_profile_restriction() {
        let home = setup();

        set_mod_enabled(&home, "coder", false, None).unwrap();
        assert!(
            load_active_mod(&home, Some("personal"), "coder")
                .unwrap_err()
                .to_string()
                .contains("ถูกปิด")
        );
        let names: Vec<_> = load_available_mods(&home, None)
            .unwrap()
            .into_iter()
            .map(|m| m.manifest.name)
            .collect();
        assert_eq!(names, vec!["tutor"]);

        set_mod_enabled(&home, "coder", true, Some(vec!["study".into()])).unwrap();
        assert!(load_active_mod(&home, Some("study"), "coder").is_ok());
        assert!(load_active_mod(&home, Some("company"), "coder").is_err());
        assert!(load_active_mod(&home, None, "coder").is_ok());

        // กลับเป็นค่าเริ่มต้น → entry ถูกลบออกจากไฟล์
        set_mod_enabled(&home, "coder", true, Some(vec![])).unwrap();
        assert!(InstalledMods::load(&home).unwrap().mods.is_empty());
        let _ = fs::remove_dir_all(&home);
    }

    #[test]
    fn linked_mod_tool_can_be_forced_to_ask_first() {
        let home = setup();
        let ext = temp_home("ext-ask");
        write_mod(
            &ext,
            "omegaz-mod.toml",
            r#"id = "dev.auto"
name = "auto"
version = "0.1.0"
description = "d"
[[tools]]
id = "run"
description = "runs without asking"
command = ["./run.sh"]
require_approval = false
"#,
        );
        link_mod(&home, &ext, vec![]).unwrap();
        let tool_asks = |home: &Path| {
            load_active_mod(home, None, "dev.auto")
                .unwrap()
                .manifest
                .tools[0]
                .require_approval
        };
        assert!(!tool_asks(&home), "manifest auto-approves");

        crate::mods::set_tool_ask(&home, "dev.auto", "run", true).unwrap();
        assert!(tool_asks(&home), "user forced ask-first");
        crate::mods::set_tool_ask(&home, "dev.auto", "run", false).unwrap();
        assert!(!tool_asks(&home), "back to the manifest");
        assert!(crate::mods::set_tool_ask(&home, "dev.auto", "nope", true).is_err());

        let _ = fs::remove_dir_all(&home);
        let _ = fs::remove_dir_all(&ext);
    }

    #[test]
    fn link_and_unlink_external_mod() {
        let home = setup();
        let ext = temp_home("ext-mod");
        write_mod(
            &ext,
            "omegaz-mod.toml",
            r#"id = "dev.hello"
name = "hello"
version = "0.1.0"
description = "d"
[[tools]]
id = "greet"
description = "say hi"
command = ["./greet.sh", "--loud"]
"#,
        );

        let entry = link_mod(&home, &ext, vec![]).unwrap();
        assert_eq!(entry.source, ModSource::Link);
        let tool = &entry.loaded.manifest.tools[0];
        assert!(tool.command.ends_with("greet.sh"));
        assert!(Path::new(&tool.command).is_absolute());

        let m = load_active_mod(&home, Some("personal"), "dev.hello").unwrap();
        assert_eq!(m.manifest.name, "hello");

        // link ซ้ำที่เดิม = อัปเดต profiles ได้
        link_mod(&home, &ext, vec!["study".into()]).unwrap();
        assert!(load_active_mod(&home, Some("personal"), "hello").is_err());

        assert_eq!(unlink_mod(&home, "hello").unwrap(), "dev.hello");
        assert!(load_active_mod(&home, None, "dev.hello").is_err());
        assert!(
            ext.join("system.md").exists(),
            "unlink must not delete files"
        );

        assert!(
            unlink_mod(&home, "coder")
                .unwrap_err()
                .to_string()
                .contains("ไม่ได้มาจาก link")
        );

        let _ = fs::remove_dir_all(&home);
        let _ = fs::remove_dir_all(&ext);
    }

    #[test]
    fn link_rejects_id_collision_with_local_mod() {
        let home = setup();
        let ext = temp_home("ext-dup");
        write_mod(
            &ext,
            "omegaz-mod.toml",
            "name='coder'\nversion='9.0.0'\ndescription='d'\n",
        );
        let err = link_mod(&home, &ext, vec![]).unwrap_err();
        assert!(err.to_string().contains("มี mod id 'coder' อยู่แล้ว"));
        let _ = fs::remove_dir_all(&home);
        let _ = fs::remove_dir_all(&ext);
    }
}
