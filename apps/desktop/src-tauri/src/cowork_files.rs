//! Cowork Files tab: the task's folder tree, a file viewer / editor, and per-file diffs.
//!
//! The folder is the task's sandbox copy once it exists (editable), otherwise the real
//! workspace (read-only: nothing here may write to the project directly; changes reach
//! it only through Review).

use std::path::PathBuf;

use omegaz_core::config;
use omegaz_core::cowork::CoworkTask;
use omegaz_core::cowork::files::{self, DirEntry, FileContent};
use omegaz_core::patch;
use serde::Serialize;

use crate::commands::open_cowork_store;
use crate::cowork_runner::CoworkRunner;

fn err(e: impl std::fmt::Display) -> String {
    format!("{e:#}")
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum RootKind {
    Sandbox,
    Workspace,
}

struct TaskRoot {
    task: CoworkTask,
    dir: PathBuf,
    kind: RootKind,
}

fn load_task(task_id: &str) -> Result<CoworkTask, String> {
    let home = config::omegaz_home().map_err(err)?;
    open_cowork_store(&home)?
        .get_task(task_id)
        .map_err(err)?
        .ok_or_else(|| format!("Cowork task '{task_id}' not found"))
}

/// The sandbox copy when there is one, else the real workspace (read-only).
fn task_root(task_id: &str) -> Result<TaskRoot, String> {
    let task = load_task(task_id)?;
    if let Some(sbx) = &task.sandbox {
        let dir = PathBuf::from(&sbx.work_dir);
        if dir.is_dir() {
            return Ok(TaskRoot {
                task,
                dir,
                kind: RootKind::Sandbox,
            });
        }
    }
    let ws = PathBuf::from(&task.workspace);
    if patch::is_too_broad_workspace(&ws) {
        return Err(patch::too_broad_workspace_message(&ws));
    }
    if !ws.is_dir() {
        return Err(format!("{} no longer exists", ws.display()));
    }
    Ok(TaskRoot {
        task,
        dir: ws,
        kind: RootKind::Workspace,
    })
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct FolderListing {
    pub root: RootKind,
    /// files can be saved (only in the sandbox copy)
    pub editable: bool,
    pub entries: Vec<DirEntry>,
}

#[tauri::command]
pub fn cowork_list_dir(task_id: String, path: String) -> Result<FolderListing, String> {
    let root = task_root(&task_id)?;
    Ok(FolderListing {
        root: root.kind,
        editable: root.kind == RootKind::Sandbox,
        entries: files::list_dir(&root.dir, &path).map_err(err)?,
    })
}

/// Files whose path contains every word of `query`, for the tree's search box.
#[tauri::command]
pub fn cowork_find_files(task_id: String, query: String) -> Result<Vec<DirEntry>, String> {
    let root = task_root(&task_id)?;
    files::find_files(&root.dir, &query, 100).map_err(err)
}

#[tauri::command]
pub fn cowork_read_file(task_id: String, path: String) -> Result<FileContent, String> {
    let root = task_root(&task_id)?;
    files::read_file(&root.dir, &path).map_err(err)
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct FileVersions {
    /// the left side: the file at the sandbox baseline, or in the real workspace now;
    /// `None` when it didn't exist there
    pub original: Option<String>,
    /// the right side: the file in the sandbox now; `None` when deleted
    pub current: Option<String>,
    /// either side isn't text (or is too large to diff here)
    pub binary: bool,
}

fn text_of(bytes: Option<Vec<u8>>) -> (Option<String>, bool) {
    match bytes {
        None => (None, false),
        Some(b) if b.len() as u64 > files::MAX_EDIT_BYTES || b.contains(&0) => (None, true),
        Some(b) => match String::from_utf8(b) {
            Ok(s) => (Some(s), false),
            Err(_) => (None, true),
        },
    }
}

/// Both sides of a file's diff. `against`: "baseline" (when the task started) or
/// "workspace" (the real project now).
#[tauri::command]
pub fn cowork_file_versions(
    task_id: String,
    path: String,
    against: String,
) -> Result<FileVersions, String> {
    let root = task_root(&task_id)?;
    if root.kind != RootKind::Sandbox {
        return Err("This task has no sandbox copy yet, so there is nothing to compare.".into());
    }
    let rel = path.trim();
    let current_path = root.dir.join(rel);
    // validates the path (no escape) as a side effect
    let current = match files::read_file(&root.dir, rel) {
        Ok(_) => std::fs::read(&current_path).ok(),
        Err(_) if !current_path.exists() => None,
        Err(e) => return Err(err(e)),
    };
    let original = if against == "workspace" {
        let ws = PathBuf::from(&root.task.workspace);
        match files::read_file(&ws, rel) {
            Ok(_) => std::fs::read(ws.join(rel)).ok(),
            Err(_) => None,
        }
    } else {
        let home = config::omegaz_home().map_err(err)?;
        crate::cowork_review::sandbox_for(&home, &root.task.id)
            .baseline_file(rel)
            .map_err(err)?
    };
    let (original, b1) = text_of(original);
    let (current, b2) = text_of(current);
    Ok(FileVersions {
        original,
        current,
        binary: b1 || b2,
    })
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SavedFile {
    pub version: String,
    pub task: CoworkTask,
}

/// Saves an edit into the sandbox copy (never the real project). Refused while the agent
/// is running a step, and when the file changed since `expected_version` was read.
#[tauri::command]
pub fn cowork_write_file(
    task_id: String,
    path: String,
    content: String,
    expected_version: Option<String>,
    runner: tauri::State<'_, CoworkRunner>,
) -> Result<SavedFile, String> {
    if runner.is_running(&task_id) {
        return Err(
            "The agent is working on this task. Pause it (or wait for the step to end) before editing."
                .into(),
        );
    }
    save(&task_id, &path, &content, expected_version.as_deref())
}

fn save(
    task_id: &str,
    path: &str,
    content: &str,
    expected_version: Option<&str>,
) -> Result<SavedFile, String> {
    let root = task_root(task_id)?;
    if root.kind != RootKind::Sandbox {
        return Err(
            "Files can only be edited in the task's sandbox copy, which is created when the first step runs."
                .into(),
        );
    }
    let version = files::write_file(&root.dir, path, content, expected_version).map_err(err)?;
    let mut task = root.task;
    let rel = path.trim().trim_start_matches("./").to_string();
    if !task.user_edited.contains(&rel) {
        task.user_edited.push(rel);
    }
    task.updated_at = crate::commands::now_unix_secs();
    let home = config::omegaz_home().map_err(err)?;
    open_cowork_store(&home)?.upsert_task(&task).map_err(err)?;
    Ok(SavedFile { version, task })
}
