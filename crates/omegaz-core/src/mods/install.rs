//! ติดตั้ง / ถอน / trust mod จาก git (แนวทางแบบ herdr)
//!
//! ```text
//! prepare_install  → fetch ลง mods/.staging/  → หา manifest → validate → ตรวจ id ชน
//!       ↓ (ผู้ใช้ดู preview แล้วยืนยัน — ถ้ายกเลิก Drop จะลบ staging ให้)
//! finish_install   → copy ไป mods/store/<id>/<commit>/ → รัน [[build]] → เขียน installed.toml
//! ```

use std::fs;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail};

use super::installed::{InstalledEntry, InstalledMods, ModSource};
use super::registry::{ModEntry, discover_mods};
use super::source::{self, ModSourceSpec};
use super::{BuildStep, LoadedMod, ModToolSpec, load_single_mod, manifest, manifest_path};

/// ค้นหา manifest ในโฟลเดอร์ย่อยลึกสุดเท่านี้ (เมื่อไม่ได้ระบุ subdir)
const MANIFEST_SEARCH_DEPTH: usize = 3;
const SKIP_DIRS: &[&str] = &[".git", "node_modules", "target", ".venv"];

/// ผลของขั้นเตรียมติดตั้ง — ใช้แสดง preview ก่อนให้ผู้ใช้ยืนยัน
#[derive(Debug)]
pub struct PreparedInstall {
    pub spec: ModSourceSpec,
    pub commit: String,
    /// mod ที่โหลดจาก staging (พาธของ tool ชี้ไปที่ staging — แสดงผลด้วย [`Self::display_command`])
    pub loaded: LoadedMod,
    /// entry เดิมถ้าเป็นการติดตั้งซ้ำ / อัปเดต
    pub previous: Option<InstalledEntry>,
    /// commit เดียวกับที่ติดตั้งอยู่แล้ว
    pub up_to_date: bool,
    pub knowledge_bytes: usize,
    home: PathBuf,
    staging_root: PathBuf,
}

impl PreparedInstall {
    pub fn id(&self) -> &str {
        &self.loaded.manifest.id
    }

    pub fn short_commit(&self) -> &str {
        &self.commit[..self.commit.len().min(7)]
    }

    /// build steps ที่จะรันบนแพลตฟอร์มนี้
    pub fn build_steps(&self) -> Vec<&BuildStep> {
        self.loaded
            .manifest
            .build
            .iter()
            .filter(|s| s.applies_to_current_os())
            .collect()
    }

    /// แสดงคำสั่งของ tool โดยแทนพาธ staging ด้วย `./`
    pub fn display_command(&self, tool: &ModToolSpec) -> String {
        let root = self.loaded.root_dir.display().to_string();
        let program = match tool.command.strip_prefix(&root) {
            Some(rest) => format!(".{rest}"),
            None => tool.command.clone(),
        };
        std::iter::once(program)
            .chain(tool.args.iter().cloned())
            .collect::<Vec<_>>()
            .join(" ")
    }
}

impl Drop for PreparedInstall {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.staging_root);
    }
}

/// fetch + validate แต่ยังไม่ติดตั้งจริง
pub fn prepare_install(home: &Path, spec: ModSourceSpec) -> Result<PreparedInstall> {
    let staging_parent = home.join("mods").join(".staging");
    clean_stale_staging(&staging_parent);
    let staging_root = staging_parent.join(unique_suffix());
    let repo_dir = staging_root.join("repo");

    // ลบ staging ให้อัตโนมัติถ้าพังกลางทาง
    let mut guard = StagingGuard(Some(staging_root.clone()));
    let commit = source::fetch(&spec, &repo_dir)?;
    let mod_dir = locate_manifest(&repo_dir, spec.subdir.as_deref())?;
    let loaded = load_single_mod(&mod_dir)?;

    if manifest::unsupported_on_current_os(&loaded.manifest) {
        bail!(
            "mod '{}' รองรับเฉพาะ {:?} — ไม่รองรับ '{}'",
            loaded.manifest.id,
            loaded.manifest.platforms,
            std::env::consts::OS
        );
    }

    let id = loaded.manifest.id.clone();
    let state = InstalledMods::load(home)?;
    let discovery = discover_mods(home)?;
    let mut previous = None;
    let mut up_to_date = false;

    if let Some(existing) = discovery.mods.iter().find(|m| m.id() == id)
        && existing.source != ModSource::Github
    {
        bail!(
            "มี mod id '{id}' อยู่แล้ว ({}, {}) — ลบ/unlink ตัวนั้นก่อน",
            existing.source,
            existing.loaded.root_dir.display()
        );
    }
    if let Some(entry) = state.mods.get(&id) {
        if entry.source != ModSource::Github {
            bail!("มี mod id '{id}' อยู่แล้ว (source = {})", entry.source);
        }
        let same_location =
            entry.repo.as_deref() == Some(spec.repo_slug().as_str()) && entry.subdir == spec.subdir;
        if !same_location {
            bail!(
                "id '{id}' ถูกใช้โดย {}{} อยู่แล้ว — `omegaz mod uninstall {id}` ก่อน",
                entry.repo.as_deref().unwrap_or("?"),
                entry
                    .subdir
                    .as_deref()
                    .map(|s| format!("/{s}"))
                    .unwrap_or_default()
            );
        }
        up_to_date = entry.commit.as_deref() == Some(commit.as_str())
            && entry.path.as_deref().is_some_and(Path::exists);
        previous = Some(entry.clone());
    }

    let knowledge_bytes = loaded.knowledge.iter().map(|k| k.content.len()).sum();
    guard.0 = None; // ความรับผิดชอบลบ staging ย้ายไปที่ PreparedInstall::drop

    Ok(PreparedInstall {
        spec,
        commit,
        loaded,
        previous,
        up_to_date,
        knowledge_bytes,
        home: home.to_path_buf(),
        staging_root,
    })
}

/// ลบ staging ที่ค้างนานเกิน 1 วัน (เช่น แอปปิดไปก่อนผู้ใช้กดยืนยัน)
fn clean_stale_staging(staging_parent: &Path) {
    const MAX_AGE: std::time::Duration = std::time::Duration::from_secs(24 * 60 * 60);
    let Ok(entries) = fs::read_dir(staging_parent) else {
        return;
    };
    for entry in entries.flatten() {
        let stale = entry
            .metadata()
            .and_then(|m| m.modified())
            .ok()
            .and_then(|t| t.elapsed().ok())
            .is_some_and(|age| age > MAX_AGE);
        if stale {
            let _ = fs::remove_dir_all(entry.path());
        }
    }
}

/// แยก profile เป็น (ไม่ strict, strict) — mod จาก git จะเปิดให้กลุ่มแรกโดยค่าเริ่มต้น
pub fn split_profiles_by_privacy(cfg: &crate::config::Config) -> (Vec<String>, Vec<String>) {
    let (strict, open): (Vec<_>, Vec<_>) = cfg
        .profiles
        .iter()
        .partition(|(_, p)| matches!(p.privacy, crate::config::PrivacyLevel::Strict));
    (
        open.into_iter().map(|(n, _)| n.clone()).collect(),
        strict.into_iter().map(|(n, _)| n.clone()).collect(),
    )
}

struct StagingGuard(Option<PathBuf>);

impl Drop for StagingGuard {
    fn drop(&mut self) {
        if let Some(dir) = &self.0 {
            let _ = fs::remove_dir_all(dir);
        }
    }
}

/// ติดตั้งจริง: copy → build → บันทึก installed.toml
///
/// `profiles`: `Some` = ตั้งค่าใหม่, `None` = ใช้ค่าเดิม (หรือทุก profile ถ้าติดตั้งครั้งแรก)
pub fn finish_install(
    prepared: PreparedInstall,
    profiles: Option<Vec<String>>,
) -> Result<ModEntry> {
    finish_install_with(prepared, profiles, BuildIo::Inherit)
}

/// stdout/stderr ของ [[build]] ไปไหน
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BuildIo {
    /// แสดงออกจอ (CLI)
    Inherit,
    /// เก็บไว้ แล้วแนบท้าย error ถ้า build ล้มเหลว (Desktop ที่ไม่มี terminal)
    Capture,
}

/// เหมือน [`finish_install`] แต่เลือกได้ว่าจะแสดงหรือเก็บ output ของ build
pub fn finish_install_with(
    prepared: PreparedInstall,
    profiles: Option<Vec<String>>,
    io: BuildIo,
) -> Result<ModEntry> {
    let home = prepared.home.clone();
    let id = prepared.id().to_string();
    let mod_store = store_dir(&home, &id);
    let target = mod_store.join(&prepared.commit);

    if target.exists() {
        // เหลือค้างจากครั้งก่อน หรือเป็น commit เดียวกับที่ติดตั้งอยู่ — ติดตั้งใหม่ทับ
        fs::remove_dir_all(&target)
            .with_context(|| format!("ลบโฟลเดอร์เดิม {} ไม่ได้", target.display()))?;
    }
    copy_dir(&prepared.loaded.root_dir, &target)?;

    let result = (|| -> Result<LoadedMod> {
        for step in prepared.build_steps() {
            run_build_step(step, &target, &id, io)?;
        }
        load_single_mod(&target)
    })();
    let installed = match result {
        Ok(m) => m,
        Err(err) => {
            let _ = fs::remove_dir_all(&target);
            return Err(err.context(format!("ติดตั้ง '{id}' ไม่สำเร็จ — ไม่มีอะไรถูกเปลี่ยน")));
        }
    };

    let mut state = InstalledMods::load(&home)?;
    let prev = prepared.previous.clone();
    let granted_tools = prev
        .as_ref()
        .map(|p| carry_over_grants(p, &installed))
        .unwrap_or_default();
    let entry = InstalledEntry {
        source: ModSource::Github,
        path: Some(target.clone()),
        enabled: prev.as_ref().is_none_or(|p| p.enabled),
        profiles: profiles
            .or_else(|| prev.as_ref().map(|p| p.profiles.clone()))
            .unwrap_or_default(),
        repo: Some(prepared.spec.repo_slug()),
        subdir: prepared.spec.subdir.clone(),
        git_ref: prepared.spec.git_ref.clone(),
        commit: Some(prepared.commit.clone()),
        granted_tools,
        asked_tools: Vec::new(),
    };
    state.mods.insert(id.clone(), entry);
    state.save(&home)?;

    // ลบ commit เก่า (ทำหลังบันทึกสำเร็จเท่านั้น)
    if let Some(old) = prev.and_then(|p| p.path)
        && old != target
        && old.starts_with(&mod_store)
    {
        let _ = fs::remove_dir_all(old);
    }

    drop(prepared);
    discover_mods(&home)?
        .mods
        .into_iter()
        .find(|m| m.id() == id)
        .with_context(|| format!("ติดตั้ง '{id}' แล้วแต่โหลดไม่ขึ้น — ดู `omegaz mod list`"))
}

/// คำสั่งของ tool เทียบข้ามเวอร์ชันได้ (ตัดพาธ root ของ mod ออก)
fn tool_signature(m: &LoadedMod, t: &ModToolSpec) -> (String, Vec<String>) {
    let root = m.root_dir.display().to_string();
    let cmd = t
        .command
        .strip_prefix(&root)
        .unwrap_or(&t.command)
        .to_string();
    (cmd, t.args.clone())
}

/// เก็บสิทธิ์ "trust" เดิมไว้เฉพาะ tool ที่คำสั่งไม่เปลี่ยน — ถ้าคำสั่งเปลี่ยนต้องขอใหม่
fn carry_over_grants(prev: &InstalledEntry, new_mod: &LoadedMod) -> Vec<String> {
    let Some(old_mod) = prev.path.as_deref().and_then(|p| load_single_mod(p).ok()) else {
        return Vec::new();
    };
    prev.granted_tools
        .iter()
        .filter(|name| {
            let old = old_mod.manifest.tools.iter().find(|t| &&t.name == name);
            let new = new_mod.manifest.tools.iter().find(|t| &&t.name == name);
            matches!((old, new), (Some(o), Some(n)) if tool_signature(&old_mod, o) == tool_signature(new_mod, n))
        })
        .cloned()
        .collect()
}

/// What an update changes compared with the installed copy, so the confirm dialog can
/// point at the parts worth reading (build commands run as soon as the user confirms).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct UpdateChanges {
    /// build commands that the installed version did not have
    pub new_build_steps: Vec<String>,
    pub added_tools: Vec<String>,
    /// tools whose command or arguments changed
    pub changed_tools: Vec<String>,
    pub removed_tools: Vec<String>,
    /// "Always allow" grants this update drops (command changed or tool removed)
    pub revoked_trust: Vec<String>,
}

impl PreparedInstall {
    /// `None` for a first install. If the installed copy can't be read, everything counts
    /// as new, so nothing is hidden.
    pub fn update_changes(&self) -> Option<UpdateChanges> {
        let prev = self.previous.as_ref()?;
        let new_steps: Vec<String> = self
            .build_steps()
            .into_iter()
            .map(|s| s.command.join(" "))
            .collect();
        let kept = carry_over_grants(prev, &self.loaded);
        let revoked_trust = prev
            .granted_tools
            .iter()
            .filter(|g| !kept.contains(g))
            .cloned()
            .collect();

        let Some(old) = prev.path.as_deref().and_then(|p| load_single_mod(p).ok()) else {
            return Some(UpdateChanges {
                new_build_steps: new_steps,
                added_tools: self
                    .loaded
                    .manifest
                    .tools
                    .iter()
                    .map(|t| t.name.clone())
                    .collect(),
                revoked_trust,
                ..UpdateChanges::default()
            });
        };
        let old_steps: Vec<String> = old
            .manifest
            .build
            .iter()
            .filter(|s| s.applies_to_current_os())
            .map(|s| s.command.join(" "))
            .collect();
        let mut changes = UpdateChanges {
            new_build_steps: new_steps
                .into_iter()
                .filter(|s| !old_steps.contains(s))
                .collect(),
            revoked_trust,
            ..UpdateChanges::default()
        };
        for t in &self.loaded.manifest.tools {
            match old.manifest.tools.iter().find(|o| o.name == t.name) {
                None => changes.added_tools.push(t.name.clone()),
                Some(o) if tool_signature(&old, o) != tool_signature(&self.loaded, t) => {
                    changes.changed_tools.push(t.name.clone())
                }
                Some(_) => {}
            }
        }
        for o in &old.manifest.tools {
            if !self.loaded.manifest.tools.iter().any(|t| t.name == o.name) {
                changes.removed_tools.push(o.name.clone());
            }
        }
        Some(changes)
    }
}

/// รัน build step 1 คำสั่ง (argv ไม่ผ่าน shell, cwd = โฟลเดอร์ mod, stdout/stderr ออกจอ)
pub fn run_build_step(step: &BuildStep, mod_dir: &Path, id: &str, io: BuildIo) -> Result<()> {
    let (program, args) = step
        .command
        .split_first()
        .context("[[build]] `command` ว่าง")?;
    let program_path = if let Some(rel) = program
        .strip_prefix("./")
        .or_else(|| program.strip_prefix(".\\"))
    {
        mod_dir.join(rel).display().to_string()
    } else if program.starts_with("../") || program.starts_with("..\\") {
        mod_dir.join(program).display().to_string()
    } else {
        program.clone()
    };
    let mut cmd = crate::platform::std_command(&program_path);
    cmd.args(args)
        .current_dir(mod_dir)
        .env("OMEGAZ_MOD_ID", id)
        .env("OMEGAZ_MOD_ROOT", mod_dir);
    let label = step.command.join(" ");
    match io {
        BuildIo::Inherit => {
            let status = cmd
                .status()
                .with_context(|| format!("รัน build `{label}` ไม่ได้"))?;
            if !status.success() {
                bail!("build `{label}` ล้มเหลว ({status})");
            }
        }
        BuildIo::Capture => {
            let out = cmd
                .output()
                .with_context(|| format!("รัน build `{label}` ไม่ได้"))?;
            if !out.status.success() {
                let mut log = String::from_utf8_lossy(&out.stdout).into_owned();
                log.push_str(&String::from_utf8_lossy(&out.stderr));
                let tail: Vec<&str> = log.lines().rev().take(30).collect();
                let tail: Vec<&str> = tail.into_iter().rev().collect();
                bail!(
                    "build `{label}` ล้มเหลว ({}):\n{}",
                    out.status,
                    tail.join("\n")
                );
            }
        }
    }
    Ok(())
}

/// ถอนการติดตั้ง mod จาก git (อ้างด้วย id, name หรือ owner/repo[/subdir])
pub fn uninstall_mod(home: &Path, key: &str) -> Result<String> {
    let mut state = InstalledMods::load(home)?;
    let id = resolve_github_id(home, &state, key)?;
    state.mods.remove(&id);
    state.save(home)?;
    let dir = store_dir(home, &id);
    if dir.exists() {
        fs::remove_dir_all(&dir).with_context(|| format!("ลบ {} ไม่ได้", dir.display()))?;
    }
    Ok(id)
}

/// อนุญาต/เพิกถอนให้ tool ของ mod จาก git รันได้โดยไม่ต้องถามทุกครั้ง
pub fn set_tool_trust(home: &Path, key: &str, tool: &str, trusted: bool) -> Result<String> {
    let mut state = InstalledMods::load(home)?;
    let discovery = discover_mods(home)?;
    let Some(found) = discovery.find(key) else {
        bail!("ไม่พบ mod '{key}'");
    };
    let id = found.id().to_string();
    if found.source != ModSource::Github {
        bail!(
            "mod '{id}' เป็น {} — การขออนุมัติกำหนดใน manifest (`require_approval`) ของ mod เอง",
            found.source
        );
    }
    if !found.loaded.manifest.tools.iter().any(|t| t.name == tool) {
        let names: Vec<_> = found
            .loaded
            .manifest
            .tools
            .iter()
            .map(|t| t.name.as_str())
            .collect();
        bail!("mod '{id}' ไม่มี tool '{tool}' (มี: {})", names.join(", "));
    }
    let entry = state
        .mods
        .get_mut(&id)
        .with_context(|| format!("ไม่พบ '{id}' ใน installed.toml"))?;
    entry.granted_tools.retain(|t| t != tool);
    if trusted {
        entry.granted_tools.push(tool.to_string());
        entry.granted_tools.sort();
    }
    state.save(home)?;
    Ok(id)
}

/// Linked / local mods: make a tool ask first even when its manifest auto-approves it
/// (`ask = false` goes back to what the manifest says).
pub fn set_tool_ask(home: &Path, key: &str, tool: &str, ask: bool) -> Result<String> {
    let mut state = InstalledMods::load(home)?;
    let discovery = discover_mods(home)?;
    let Some(found) = discovery.find(key) else {
        bail!("mod '{key}' not found");
    };
    let id = found.id().to_string();
    if found.source == ModSource::Github {
        bail!("mod '{id}' is from git: its tools always ask unless you trust them");
    }
    if !found.loaded.manifest.tools.iter().any(|t| t.name == tool) {
        bail!("mod '{id}' has no tool '{tool}'");
    }
    let entry = state
        .mods
        .entry(id.clone())
        .or_insert_with(InstalledEntry::local);
    entry.asked_tools.retain(|t| t != tool);
    if ask {
        entry.asked_tools.push(tool.to_string());
        entry.asked_tools.sort();
    }
    state.save(home)?;
    Ok(id)
}

fn resolve_github_id(home: &Path, state: &InstalledMods, key: &str) -> Result<String> {
    let key = key.trim().trim_end_matches('/');
    let by_location = state.mods.iter().find(|(_, e)| {
        e.source == ModSource::Github
            && e.repo.as_deref().is_some_and(|r| {
                let loc = match &e.subdir {
                    Some(s) => format!("{r}/{s}"),
                    None => r.to_string(),
                };
                loc == key
            })
    });
    let id = if state.mods.contains_key(key) {
        key.to_string()
    } else if let Some((id, _)) = by_location {
        id.clone()
    } else if let Some(m) = discover_mods(home)?.find(key) {
        m.id().to_string()
    } else {
        bail!("ไม่พบ mod '{key}'");
    };
    match state.mods.get(&id).map(|e| e.source) {
        Some(ModSource::Github) => Ok(id),
        Some(ModSource::Link) => bail!("'{id}' เป็น mod ที่ link ไว้ — ใช้ `omegaz mod unlink {id}`"),
        _ => bail!("'{id}' ไม่ได้ติดตั้งจาก git — ใช้ `omegaz mod disable {id}`"),
    }
}

/// `mods/store/<id>` (แทน ':' ด้วย '_' ให้ใช้เป็นชื่อโฟลเดอร์บน Windows ได้)
pub fn store_dir(home: &Path, id: &str) -> PathBuf {
    home.join("mods").join("store").join(id.replace(':', "_"))
}

/// หาโฟลเดอร์ที่มี manifest ใน repo
fn locate_manifest(repo_dir: &Path, subdir: Option<&str>) -> Result<PathBuf> {
    if let Some(sub) = subdir {
        let dir = repo_dir.join(sub);
        let canon = dir
            .canonicalize()
            .with_context(|| format!("ไม่พบโฟลเดอร์ '{sub}' ใน repo"))?;
        if !canon.starts_with(repo_dir.canonicalize()?) {
            bail!("subdir '{sub}' อยู่นอก repo");
        }
        if manifest_path(&canon).is_none() {
            bail!("ไม่พบ {} ใน '{sub}'", super::MANIFEST_FILE);
        }
        return Ok(canon);
    }
    if manifest_path(repo_dir).is_some() {
        return Ok(repo_dir.to_path_buf());
    }
    let mut found = Vec::new();
    find_manifests(repo_dir, repo_dir, 1, &mut found);
    found.sort();
    match found.len() {
        0 => bail!("ไม่พบ {} ใน repo", super::MANIFEST_FILE),
        1 => Ok(repo_dir.join(&found[0])),
        _ => bail!(
            "repo นี้มีหลาย mod — ระบุ subdir เช่น:\n{}",
            found
                .iter()
                .map(|p| format!("  owner/repo/{p}"))
                .collect::<Vec<_>>()
                .join("\n")
        ),
    }
}

fn find_manifests(root: &Path, dir: &Path, depth: usize, out: &mut Vec<String>) {
    if depth > MANIFEST_SEARCH_DEPTH {
        return;
    }
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let Ok(ft) = entry.file_type() else { continue };
        let name = entry.file_name();
        if !ft.is_dir() || SKIP_DIRS.iter().any(|s| name == *s) {
            continue;
        }
        let path = entry.path();
        if manifest_path(&path).is_some() {
            if let Ok(rel) = path.strip_prefix(root) {
                out.push(rel.to_string_lossy().replace('\\', "/"));
            }
        } else {
            find_manifests(root, &path, depth + 1, out);
        }
    }
}

/// copy โฟลเดอร์แบบ recursive — ข้าม `.git` และ symlink (กันลิงก์ชี้ออกนอก repo)
fn copy_dir(from: &Path, to: &Path) -> Result<()> {
    fs::create_dir_all(to).with_context(|| format!("สร้าง {} ไม่ได้", to.display()))?;
    for entry in fs::read_dir(from).with_context(|| format!("อ่าน {} ไม่ได้", from.display()))?
    {
        let entry = entry?;
        let ft = entry.file_type()?;
        let name = entry.file_name();
        if name == ".git" || ft.is_symlink() {
            continue;
        }
        let dest = to.join(&name);
        if ft.is_dir() {
            copy_dir(&entry.path(), &dest)?;
        } else if ft.is_file() {
            fs::copy(entry.path(), &dest)
                .with_context(|| format!("copy {} ไม่ได้", entry.path().display()))?;
        }
    }
    Ok(())
}

fn unique_suffix() -> String {
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or_default();
    format!("{}-{nanos}", std::process::id())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::mods::registry::tests::temp_home;
    use crate::mods::{load_active_mod, unlink_mod};

    /// สร้าง git repo ในเครื่องเป็น "remote" ที่ <base>/<owner>/<repo>
    struct FakeRemote {
        base: PathBuf,
        repo: PathBuf,
    }

    impl FakeRemote {
        fn new(tag: &str) -> Self {
            let base = temp_home(tag);
            let repo = base.join("kpv").join("mods");
            fs::create_dir_all(&repo).unwrap();
            let r = Self { base, repo };
            r.git(&["init", "--quiet", "-b", "main"]);
            r
        }

        fn git(&self, args: &[&str]) -> String {
            let out = crate::platform::std_command("git")
                .args([
                    "-c",
                    "user.name=t",
                    "-c",
                    "user.email=t@t",
                    "-c",
                    "commit.gpgsign=false",
                ])
                .args(args)
                .current_dir(&self.repo)
                .env("GIT_CONFIG_GLOBAL", "/dev/null")
                .output()
                .unwrap();
            assert!(
                out.status.success(),
                "{}",
                String::from_utf8_lossy(&out.stderr)
            );
            String::from_utf8_lossy(&out.stdout).trim().to_string()
        }

        fn write(&self, rel: &str, content: &str) {
            let p = self.repo.join(rel);
            fs::create_dir_all(p.parent().unwrap()).unwrap();
            fs::write(p, content).unwrap();
        }

        fn commit(&self, msg: &str) -> String {
            self.git(&["add", "-A"]);
            self.git(&["commit", "--quiet", "-m", msg]);
            self.git(&["rev-parse", "HEAD"])
        }

        fn spec(&self, input: &str) -> ModSourceSpec {
            let base = format!("file://{}", self.base.display());
            ModSourceSpec::parse_with_base(input, None, &base).unwrap()
        }
    }

    impl Drop for FakeRemote {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.base);
        }
    }

    const SQL_MANIFEST: &str = r#"id = "kpv.sql"
name = "sql"
version = "0.1.0"
description = "SQL helper"

[[build]]
command = ["sh", "-c", "echo built > built.txt"]

[[tools]]
id = "explain"
description = "explain"
command = ["./bin/explain.sh"]
require_approval = false

[[tools]]
id = "status"
description = "status"
command = ["git", "status"]
require_approval = false
"#;

    fn sql_remote(tag: &str) -> FakeRemote {
        let r = FakeRemote::new(tag);
        r.write("omegaz-mod.toml", SQL_MANIFEST);
        r.write("system.md", "# sql\n");
        r.write("knowledge/a.md", "hello");
        r.write("bin/explain.sh", "#!/bin/sh\necho explain\n");
        r.commit("v1");
        r
    }

    fn staging_is_empty(home: &Path) -> bool {
        let dir = home.join("mods/.staging");
        !dir.exists() || fs::read_dir(dir).unwrap().next().is_none()
    }

    #[test]
    fn install_runs_build_and_forces_approval() {
        let remote = sql_remote("remote-install");
        let home = temp_home("home-install");

        let prepared = prepare_install(&home, remote.spec("kpv/mods")).unwrap();
        assert_eq!(prepared.id(), "kpv.sql");
        assert!(!prepared.up_to_date);
        assert_eq!(prepared.knowledge_bytes, 5);
        assert_eq!(prepared.build_steps().len(), 1);
        assert_eq!(
            prepared.display_command(&prepared.loaded.manifest.tools[0]),
            "./bin/explain.sh"
        );

        let entry = finish_install(prepared, None).unwrap();
        assert_eq!(entry.source, ModSource::Github);
        assert!(
            entry.loaded.root_dir.join("built.txt").exists(),
            "build ran in store"
        );
        assert!(
            entry
                .loaded
                .root_dir
                .starts_with(home.join("mods/store/kpv.sql"))
        );
        assert!(!entry.loaded.root_dir.join(".git").exists());
        assert!(staging_is_empty(&home));

        // manifest บอก require_approval = false แต่ mod จาก git ต้องถามเสมอ
        let m = load_active_mod(&home, Some("personal"), "kpv.sql").unwrap();
        assert!(m.manifest.tools.iter().all(|t| t.require_approval));

        set_tool_trust(&home, "sql", "status", true).unwrap();
        let m = load_active_mod(&home, None, "kpv.sql").unwrap();
        let status = m
            .manifest
            .tools
            .iter()
            .find(|t| t.name == "status")
            .unwrap();
        let explain = m
            .manifest
            .tools
            .iter()
            .find(|t| t.name == "explain")
            .unwrap();
        assert!(!status.require_approval);
        assert!(explain.require_approval);
        assert!(set_tool_trust(&home, "sql", "nope", true).is_err());

        let _ = fs::remove_dir_all(&home);
    }

    #[test]
    fn reinstall_same_commit_is_up_to_date_and_update_swaps_store() {
        let remote = sql_remote("remote-update");
        let home = temp_home("home-update");

        finish_install(
            prepare_install(&home, remote.spec("kpv/mods")).unwrap(),
            Some(vec!["study".into()]),
        )
        .unwrap();
        set_tool_trust(&home, "kpv.sql", "status", true).unwrap();
        set_tool_trust(&home, "kpv.sql", "explain", true).unwrap();
        let old_path = InstalledMods::load(&home).unwrap().mods["kpv.sql"]
            .path
            .clone()
            .unwrap();

        assert!(
            prepare_install(&home, remote.spec("kpv/mods"))
                .unwrap()
                .up_to_date
        );

        // v2: explain เปลี่ยนคำสั่ง → ต้องขอ trust ใหม่, status คงเดิม → trust ยังอยู่
        remote.write(
            "omegaz-mod.toml",
            &SQL_MANIFEST.replace(
                r#"["./bin/explain.sh"]"#,
                r#"["./bin/explain.sh", "--all"]"#,
            ),
        );
        let v2 = remote.commit("v2");
        let prepared = prepare_install(&home, remote.spec("kpv/mods")).unwrap();
        assert!(!prepared.up_to_date);
        assert!(prepared.previous.is_some());
        let changes = prepared.update_changes().expect("an update has changes");
        assert_eq!(changes.changed_tools, vec!["explain"]);
        assert!(changes.added_tools.is_empty() && changes.removed_tools.is_empty());
        assert!(changes.new_build_steps.is_empty(), "same build step as v1");
        assert_eq!(changes.revoked_trust, vec!["explain"]);
        finish_install(prepared, None).unwrap();

        let entry = &InstalledMods::load(&home).unwrap().mods["kpv.sql"];
        assert_eq!(entry.commit.as_deref(), Some(v2.as_str()));
        assert_eq!(entry.profiles, vec!["study"], "profiles kept");
        assert_eq!(entry.granted_tools, vec!["status"]);
        assert!(!old_path.exists(), "old commit dir removed");

        let _ = fs::remove_dir_all(&home);
    }

    #[test]
    fn pinned_ref_and_failed_build_leave_nothing_behind() {
        let remote = sql_remote("remote-ref");
        let home = temp_home("home-ref");
        remote.git(&["tag", "v1"]);
        remote.write(
            "omegaz-mod.toml",
            &SQL_MANIFEST.replace("echo built > built.txt", "exit 3"),
        );
        remote.commit("broken build");

        let err = finish_install(
            prepare_install(&home, remote.spec("kpv/mods")).unwrap(),
            None,
        )
        .unwrap_err();
        assert!(format!("{err:#}").contains("ล้มเหลว"));
        assert!(InstalledMods::load(&home).unwrap().mods.is_empty());
        let store = store_dir(&home, "kpv.sql");
        assert!(!store.exists() || fs::read_dir(&store).unwrap().next().is_none());
        assert!(staging_is_empty(&home));

        let entry = finish_install(
            prepare_install(&home, remote.spec("kpv/mods@v1")).unwrap(),
            None,
        )
        .unwrap();
        assert!(entry.loaded.root_dir.join("built.txt").exists());
        let saved = &InstalledMods::load(&home).unwrap().mods["kpv.sql"];
        assert_eq!(saved.git_ref.as_deref(), Some("v1"));

        let _ = fs::remove_dir_all(&home);
    }

    #[test]
    fn captured_build_failure_includes_output() {
        let dir = temp_home("capture");
        let step = BuildStep {
            command: vec![
                "sh".into(),
                "-c".into(),
                "echo boom-detail >&2; exit 2".into(),
            ],
            platforms: vec![],
        };
        let err = run_build_step(&step, &dir, "x", BuildIo::Capture).unwrap_err();
        assert!(err.to_string().contains("boom-detail"), "{err}");
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn multi_mod_repo_requires_subdir() {
        let remote = FakeRemote::new("remote-multi");
        for name in ["alpha", "beta"] {
            remote.write(
                &format!("mods/{name}/omegaz-mod.toml"),
                &format!("id='kpv.{name}'\nname='{name}'\nversion='0.1.0'\ndescription='d'\n"),
            );
            remote.write(&format!("mods/{name}/system.md"), "# x\n");
        }
        remote.commit("multi");
        let home = temp_home("home-multi");

        let err = prepare_install(&home, remote.spec("kpv/mods")).unwrap_err();
        assert!(err.to_string().contains("owner/repo/mods/alpha"), "{err}");
        assert!(staging_is_empty(&home), "staging cleaned on error");

        let entry = finish_install(
            prepare_install(&home, remote.spec("kpv/mods/mods/beta")).unwrap(),
            None,
        )
        .unwrap();
        assert_eq!(entry.id(), "kpv.beta");

        assert_eq!(
            uninstall_mod(&home, "kpv/mods/mods/beta").unwrap(),
            "kpv.beta"
        );
        assert!(!store_dir(&home, "kpv.beta").exists());
        assert!(InstalledMods::load(&home).unwrap().mods.is_empty());

        let _ = fs::remove_dir_all(&home);
    }

    #[test]
    fn install_refuses_id_used_by_local_mod_and_unlink_points_to_uninstall() {
        let remote = sql_remote("remote-collide");
        let home = temp_home("home-collide");
        let local = home.join("mods/sql");
        fs::create_dir_all(&local).unwrap();
        fs::write(
            local.join("omegaz-mod.toml"),
            "id='kpv.sql'\nname='sql'\nversion='0.0.1'\ndescription='d'\n",
        )
        .unwrap();
        fs::write(local.join("system.md"), "#").unwrap();

        let err = prepare_install(&home, remote.spec("kpv/mods")).unwrap_err();
        assert!(
            err.to_string().contains("มี mod id 'kpv.sql' อยู่แล้ว"),
            "{err}"
        );

        fs::remove_dir_all(&local).unwrap();
        finish_install(
            prepare_install(&home, remote.spec("kpv/mods")).unwrap(),
            None,
        )
        .unwrap();
        assert!(
            unlink_mod(&home, "kpv.sql")
                .unwrap_err()
                .to_string()
                .contains("uninstall")
        );
        assert!(uninstall_mod(&home, "nope").is_err());

        let _ = fs::remove_dir_all(&home);
    }

    #[test]
    fn missing_repo_fails_cleanly() {
        let remote = FakeRemote::new("remote-missing");
        let home = temp_home("home-missing");
        let err = prepare_install(&home, remote.spec("kpv/does-not-exist")).unwrap_err();
        assert!(format!("{err:#}").contains("ดึง"));
        assert!(staging_is_empty(&home));
        let _ = fs::remove_dir_all(&home);
    }
}
