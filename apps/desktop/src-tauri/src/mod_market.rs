//! Tauri commands ของ Mod Marketplace: Browse (ค้น GitHub), Install (preview → confirm),
//! และจัดการ mod ที่ติดตั้งแล้ว (enable / profile / trust / uninstall)

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Mutex;
use std::time::{SystemTime, UNIX_EPOCH};

use omegaz_core::config;
use omegaz_core::mods::installed::InstalledMods;
use omegaz_core::mods::market::{self, MarketClient, RemoteMod, RepoCard, SearchSort};
use omegaz_core::mods::{self, BuildIo, ModSource, ModSourceSpec, PreparedInstall};
use serde::Serialize;

/// install ที่ผ่านขั้น prepare แล้ว รอผู้ใช้กดยืนยัน (Drop = ลบ staging ให้เอง)
#[derive(Default)]
pub struct PendingInstalls {
    items: Mutex<HashMap<String, PreparedInstall>>,
}

#[derive(Debug, Clone, Serialize)]
pub struct InstallToolDto {
    pub name: String,
    pub description: String,
    pub command: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct InstallPreviewDto {
    /// ใช้กับ confirm/cancel — `None` ถ้าติดตั้งอยู่แล้ว (ไม่มีอะไรต้องทำ)
    pub token: Option<String>,
    pub id: String,
    pub name: String,
    pub version: String,
    pub description: String,
    pub source: String,
    pub code_url: String,
    pub commit: String,
    /// "new" | "update" | "up_to_date"
    pub action: String,
    pub previous_commit: Option<String>,
    pub build_steps: Vec<String>,
    pub knowledge_files: usize,
    pub knowledge_bytes: usize,
    pub tools: Vec<InstallToolDto>,
    pub panel_title: Option<String>,
    pub warnings: Vec<String>,
    /// profile ที่แนะนำให้เปิด (ไม่รวม strict) — `None` = คงค่าเดิม (update)
    pub suggested_profiles: Option<Vec<String>>,
    pub strict_profiles: Vec<String>,
    /// update only: what differs from the installed copy
    pub changes: Option<UpdateChangesDto>,
    /// update only: the diff between the installed and the new commit on the git host
    pub compare_url: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct UpdateChangesDto {
    pub new_build_steps: Vec<String>,
    pub added_tools: Vec<String>,
    pub changed_tools: Vec<String>,
    pub removed_tools: Vec<String>,
    pub revoked_trust: Vec<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct ManagedToolDto {
    pub name: String,
    pub description: String,
    pub command: String,
    pub require_approval: bool,
    /// ผู้ใช้อนุญาตให้รันโดยไม่ต้องถาม (เฉพาะ mod จาก git)
    pub trusted: bool,
    /// local / link mods: the user forced "ask first" over the manifest
    pub asked: bool,
}

#[derive(Debug, Clone, Serialize)]
pub struct ManagedModDto {
    pub id: String,
    pub name: String,
    pub version: String,
    pub description: String,
    /// "local" | "link" | "github"
    pub source: String,
    pub path: String,
    pub enabled: bool,
    pub profiles: Vec<String>,
    pub repo: Option<String>,
    pub subdir: Option<String>,
    pub git_ref: Option<String>,
    pub commit: Option<String>,
    pub has_ui: bool,
    pub knowledge_count: usize,
    pub tools: Vec<ManagedToolDto>,
    pub warnings: Vec<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct ModLoadErrorDto {
    pub path: String,
    pub message: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct ProfilePrivacyDto {
    pub name: String,
    pub strict: bool,
}

#[derive(Debug, Clone, Serialize)]
pub struct ManagedModsDto {
    pub mods: Vec<ManagedModDto>,
    pub errors: Vec<ModLoadErrorDto>,
    pub profiles: Vec<ProfilePrivacyDto>,
}

fn home() -> Result<PathBuf, String> {
    config::omegaz_home().map_err(|e| e.to_string())
}

/// แปลง error เป็นข้อความ — `{:#}` ของ anyhow แสดงทั้งสายของ context
fn err(e: impl std::fmt::Display) -> String {
    format!("{e:#}")
}

fn parse_sort(sort: Option<&str>) -> SearchSort {
    match sort {
        Some("updated") => SearchSort::Updated,
        Some("relevance") => SearchSort::Relevance,
        _ => SearchSort::Stars,
    }
}

#[tauri::command]
pub async fn mod_market_search(
    query: String,
    sort: Option<String>,
    refresh: Option<bool>,
) -> Result<Vec<RepoCard>, String> {
    let home = home()?;
    let client = MarketClient::from_env(&home).map_err(err)?;
    client
        .search(
            &query,
            parse_sort(sort.as_deref()),
            refresh.unwrap_or(false),
        )
        .await
        .map_err(err)
}

#[tauri::command]
pub async fn mod_market_repo_mods(
    card: RepoCard,
    refresh: Option<bool>,
) -> Result<Vec<RemoteMod>, String> {
    let home = home()?;
    let client = MarketClient::from_env(&home).map_err(err)?;
    let mut list = client
        .repo_mods(&card, refresh.unwrap_or(false))
        .await
        .map_err(err)?;
    market::annotate_installed(&home, &mut list).map_err(err)?;
    Ok(list)
}

#[tauri::command]
pub async fn mod_install_prepare(
    source: String,
    git_ref: Option<String>,
    pending: tauri::State<'_, PendingInstalls>,
) -> Result<InstallPreviewDto, String> {
    let home = home()?;
    let spec = ModSourceSpec::parse(&source, git_ref.as_deref().filter(|r| !r.trim().is_empty()))
        .map_err(err)?;
    let home_for_task = home.clone();
    let prepared =
        tauri::async_runtime::spawn_blocking(move || mods::prepare_install(&home_for_task, spec))
            .await
            .map_err(err)?
            .map_err(err)?;

    let (open, strict) = config::load_config(&home)
        .map(|cfg| mods::install::split_profiles_by_privacy(&cfg))
        .unwrap_or_default();
    let suggested_profiles = if prepared.previous.is_some() {
        None
    } else if strict.is_empty() {
        Some(Vec::new()) // ทุก profile
    } else {
        Some(open)
    };

    let mut dto = preview_dto(&prepared, suggested_profiles, strict);
    if prepared.up_to_date {
        dto.action = "up_to_date".to_string();
        return Ok(dto); // drop prepared → ลบ staging
    }

    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or_default();
    let token = format!("{}-{nanos}", prepared.id());
    dto.token = Some(token.clone());
    pending
        .items
        .lock()
        .map_err(|_| "pending install lock poisoned".to_string())?
        .insert(token, prepared);
    Ok(dto)
}

fn preview_dto(
    p: &PreparedInstall,
    suggested_profiles: Option<Vec<String>>,
    strict_profiles: Vec<String>,
) -> InstallPreviewDto {
    let man = &p.loaded.manifest;
    let subdir = p
        .spec
        .subdir
        .as_deref()
        .map(|s| format!("/{s}"))
        .unwrap_or_default();
    InstallPreviewDto {
        token: None,
        id: man.id.clone(),
        name: man.name.clone(),
        version: man.version.clone(),
        description: man.description.clone(),
        source: p.spec.to_string(),
        code_url: format!("{}/tree/{}{subdir}", p.spec.clone_url(), p.commit),
        commit: p.commit.clone(),
        action: if p.previous.is_some() {
            "update"
        } else {
            "new"
        }
        .to_string(),
        previous_commit: p.previous.as_ref().and_then(|e| e.commit.clone()),
        build_steps: p
            .build_steps()
            .into_iter()
            .map(|s| s.command.join(" "))
            .collect(),
        knowledge_files: p.loaded.knowledge.len(),
        knowledge_bytes: p.knowledge_bytes,
        tools: man
            .tools
            .iter()
            .map(|t| InstallToolDto {
                name: t.name.clone(),
                description: t.description.clone(),
                command: p.display_command(t),
            })
            .collect(),
        panel_title: p.loaded.ui_panel.as_ref().map(|u| u.title.clone()),
        warnings: mods::manifest::warnings(man),
        suggested_profiles,
        strict_profiles,
        changes: p.update_changes().map(|c| UpdateChangesDto {
            new_build_steps: c.new_build_steps,
            added_tools: c.added_tools,
            changed_tools: c.changed_tools,
            removed_tools: c.removed_tools,
            revoked_trust: c.revoked_trust,
        }),
        compare_url: p
            .previous
            .as_ref()
            .and_then(|e| e.commit.as_deref())
            .filter(|old| *old != p.commit)
            .map(|old| format!("{}/compare/{old}...{}", p.spec.clone_url(), p.commit)),
    }
}

/// `profiles`: `None` = ใช้ค่าเดิม/ค่าเริ่มต้น, `Some([])` = ทุก profile
#[tauri::command]
pub async fn mod_install_confirm(
    token: String,
    profiles: Option<Vec<String>>,
    pending: tauri::State<'_, PendingInstalls>,
) -> Result<ManagedModDto, String> {
    let prepared = pending
        .items
        .lock()
        .map_err(|_| "pending install lock poisoned".to_string())?
        .remove(&token)
        .ok_or_else(|| "การติดตั้งนี้หมดอายุหรือถูกยกเลิกแล้ว — ลองกด Install ใหม่".to_string())?;
    let id = prepared.id().to_string();
    tauri::async_runtime::spawn_blocking(move || {
        mods::finish_install_with(prepared, profiles, BuildIo::Capture)
    })
    .await
    .map_err(err)?
    .map_err(err)?;

    let home = home()?;
    list_managed(&home)?
        .mods
        .into_iter()
        .find(|m| m.id == id)
        .ok_or_else(|| format!("ติดตั้ง '{id}' แล้วแต่โหลดไม่ขึ้น"))
}

#[tauri::command]
pub fn mod_install_cancel(token: String, pending: tauri::State<'_, PendingInstalls>) -> bool {
    pending
        .items
        .lock()
        .map(|mut m| m.remove(&token).is_some())
        .unwrap_or(false)
}

fn list_managed(home: &std::path::Path) -> Result<ManagedModsDto, String> {
    let discovery = mods::discover_mods(home).map_err(err)?;
    let state = InstalledMods::load(home).map_err(err)?;

    let mods = discovery
        .mods
        .into_iter()
        .map(|m| {
            let entry = state.mods.get(m.id());
            let granted = entry.map(|e| e.granted_tools.clone()).unwrap_or_default();
            let asked = entry.map(|e| e.asked_tools.clone()).unwrap_or_default();
            let root = m.loaded.root_dir.display().to_string();
            let man = &m.loaded.manifest;
            ManagedModDto {
                id: man.id.clone(),
                name: man.name.clone(),
                version: man.version.clone(),
                description: man.description.clone(),
                source: m.source.to_string(),
                path: root.clone(),
                enabled: m.enabled,
                profiles: m.profiles.clone(),
                repo: entry.and_then(|e| e.repo.clone()),
                subdir: entry.and_then(|e| e.subdir.clone()),
                git_ref: entry.and_then(|e| e.git_ref.clone()),
                commit: entry.and_then(|e| e.commit.clone()),
                has_ui: m.loaded.ui_panel.is_some(),
                knowledge_count: m.loaded.knowledge.len(),
                tools: man
                    .tools
                    .iter()
                    .map(|t| {
                        let program = match t.command.strip_prefix(&root) {
                            Some(rest) => format!(".{rest}"),
                            None => t.command.clone(),
                        };
                        ManagedToolDto {
                            name: t.name.clone(),
                            description: t.description.clone(),
                            command: std::iter::once(program)
                                .chain(t.args.iter().cloned())
                                .collect::<Vec<_>>()
                                .join(" "),
                            require_approval: t.require_approval,
                            trusted: m.source == ModSource::Github && granted.contains(&t.name),
                            asked: m.source != ModSource::Github && asked.contains(&t.name),
                        }
                    })
                    .collect(),
                warnings: m.warnings.clone(),
            }
        })
        .collect();

    let errors = discovery
        .errors
        .into_iter()
        .map(|e| ModLoadErrorDto {
            path: e.path.display().to_string(),
            message: e.message,
        })
        .collect();

    let profiles = config::load_config(home)
        .map(|cfg| {
            cfg.profiles
                .iter()
                .map(|(name, p)| ProfilePrivacyDto {
                    name: name.clone(),
                    strict: matches!(p.privacy, config::PrivacyLevel::Strict),
                })
                .collect()
        })
        .unwrap_or_default();

    Ok(ManagedModsDto {
        mods,
        errors,
        profiles,
    })
}

#[tauri::command]
pub fn list_managed_mods() -> Result<ManagedModsDto, String> {
    list_managed(&home()?)
}

/// `profiles`: `None` = ไม่เปลี่ยน, `Some([])` = ทุก profile
#[tauri::command]
pub fn mod_set_enabled(
    id: String,
    enabled: bool,
    profiles: Option<Vec<String>>,
) -> Result<(), String> {
    mods::set_mod_enabled(&home()?, &id, enabled, profiles)
        .map(|_| ())
        .map_err(err)
}

#[tauri::command]
pub fn mod_set_tool_trust(id: String, tool: String, trusted: bool) -> Result<(), String> {
    mods::set_tool_trust(&home()?, &id, &tool, trusted)
        .map(|_| ())
        .map_err(err)
}

/// Linked / local mods: force a tool to ask first (or go back to its manifest).
#[tauri::command]
pub fn mod_set_tool_ask(id: String, tool: String, ask: bool) -> Result<(), String> {
    mods::set_tool_ask(&home()?, &id, &tool, ask)
        .map(|_| ())
        .map_err(err)
}

/// Link a mod folder on this computer (the UI side of `omegaz mod link <path>`).
/// It starts with every profile allowed, like the CLI.
#[tauri::command]
pub fn mod_link(path: String) -> Result<String, String> {
    let dir = PathBuf::from(path.trim());
    if !dir.is_dir() {
        return Err(format!("{} is not a folder", dir.display()));
    }
    mods::link_mod(&home()?, &dir, Vec::new())
        .map(|entry| entry.id().to_string())
        .map_err(err)
}

#[tauri::command]
pub fn mod_uninstall(id: String) -> Result<String, String> {
    mods::uninstall_mod(&home()?, &id).map_err(err)
}

#[tauri::command]
pub fn mod_unlink(id: String) -> Result<String, String> {
    mods::unlink_mod(&home()?, &id).map_err(err)
}

/// เปิดลิงก์ http(s) ในเบราว์เซอร์ของระบบ (เช่น ดูโค้ด mod บน GitHub ก่อนติดตั้ง)
#[tauri::command]
pub fn open_external_url(url: String) -> Result<(), String> {
    let url = url.trim();
    let is_web = url.starts_with("https://") || url.starts_with("http://");
    if !is_web || url.chars().any(char::is_whitespace) {
        return Err("เปิดได้เฉพาะลิงก์ http(s)".to_string());
    }

    #[cfg(target_os = "macos")]
    let mut cmd = std::process::Command::new("open");
    #[cfg(target_os = "windows")]
    let mut cmd = {
        let mut c = std::process::Command::new("rundll32");
        c.arg("url.dll,FileProtocolHandler");
        c
    };
    #[cfg(all(unix, not(target_os = "macos")))]
    let mut cmd = std::process::Command::new("xdg-open");

    cmd.arg(url).spawn().map(|_| ()).map_err(err)
}

// ---------- Workspace & diff Apply (model proposes, user applies) ----------

/// Validate a workspace folder typed by the user; returns its canonical path.
#[tauri::command]
pub fn resolve_workspace(path: String) -> Result<String, String> {
    omegaz_core::patch::resolve_workspace(&path)
        .map(|p| p.display().to_string())
        .map_err(err)
}

/// Check / apply / revert a unified diff from the chat inside `workspace`.
#[tauri::command]
pub async fn apply_patch(
    workspace: String,
    patch: String,
    mode: omegaz_core::patch::PatchMode,
) -> Result<omegaz_core::patch::PatchReport, String> {
    tauri::async_runtime::spawn_blocking(move || {
        let dir = omegaz_core::patch::resolve_workspace(&workspace)?;
        omegaz_core::patch::run_patch(&dir, &patch, mode)
    })
    .await
    .map_err(err)?
    .map_err(err)
}
