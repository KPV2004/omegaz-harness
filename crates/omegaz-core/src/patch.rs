//! Apply unified diffs proposed by the model to a workspace folder, only after the user
//! clicks Apply.
//!
//! Uses `git apply`, which also works outside a git repository (as a stricter `patch`):
//! it refuses paths outside the working directory by default, checks the whole patch
//! before touching anything, and can reverse a patch for Undo.

use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::Stdio;

use anyhow::{Context, Result, bail};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum PatchMode {
    /// Dry run: would the patch apply cleanly?
    Check,
    Apply,
    /// Undo a previously applied patch
    Revert,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PatchFileStat {
    pub path: String,
    pub added: u32,
    pub removed: u32,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PatchReport {
    pub mode: PatchMode,
    /// For Check: applies cleanly. For Apply/Revert: the files were changed.
    pub ok: bool,
    pub files: Vec<PatchFileStat>,
    /// git's explanation when it fails (which hunk / file did not match)
    pub message: String,
}

/// Resolve and validate a workspace folder (`~` is expanded).
pub fn resolve_workspace(raw: &str) -> Result<PathBuf> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        bail!("ยังไม่ได้เลือกโฟลเดอร์ workspace");
    }
    let expanded = match trimmed.strip_prefix("~") {
        Some(rest) => {
            let home = directories::BaseDirs::new()
                .context("หา home directory ไม่ได้")?
                .home_dir()
                .to_path_buf();
            home.join(rest.trim_start_matches(['/', '\\']))
        }
        None => PathBuf::from(trimmed),
    };
    let canonical = crate::platform::canonicalize_clean(&expanded)
        .with_context(|| format!("ไม่พบโฟลเดอร์ {}", expanded.display()))?;
    if !canonical.is_dir() {
        bail!("{} ไม่ใช่โฟลเดอร์", canonical.display());
    }
    if is_too_broad_workspace(&canonical) {
        bail!("{}", too_broad_workspace_message(&canonical));
    }
    Ok(canonical)
}

/// A folder too broad to be a project: the whole disk (`/`, `C:\\`), a top-level folder
/// (`/Users`, `/usr`, `/Volumes`… on Unix; `C:\\Windows`, `C:\\Users`, `C:\\Program Files`,
/// `C:\\Program Files (x86)`, `C:\\ProgramData` on Windows) or the home folder itself.
/// Agents and Cowork sandboxes must not run there: a sandbox would try to copy everything,
/// and an agent would see it.
///
/// An app opened from Finder or the Dock has `/` as its current directory, so any code
/// falling back to `current_dir()` lands here.
pub fn is_too_broad_workspace(path: &Path) -> bool {
    let p = crate::platform::canonicalize_clean(path)
        .unwrap_or_else(|_| crate::platform::strip_verbatim(path.to_path_buf()));
    let Some(parent) = p.parent() else {
        return true; // the root (`/` or `C:\`)
    };

    #[cfg(windows)]
    {
        if parent.parent().is_none()
            && p.file_name()
                .and_then(|n| n.to_str())
                .is_some_and(is_windows_system_root_dir)
        {
            return true;
        }
        return directories::BaseDirs::new()
            .map(|b| b.home_dir().to_path_buf())
            .is_some_and(|home| {
                let clean_home = crate::platform::canonicalize_clean(&home)
                    .unwrap_or_else(|_| crate::platform::strip_verbatim(home));
                p.to_string_lossy()
                    .eq_ignore_ascii_case(&clean_home.to_string_lossy())
            });
    }

    #[cfg(not(windows))]
    {
        if parent.parent().is_none() {
            return true; // a top-level folder
        }
        directories::BaseDirs::new()
            .map(|b| b.home_dir().to_path_buf())
            .is_some_and(|home| p == crate::platform::canonicalize_clean(&home).unwrap_or(home))
    }
}

#[cfg(any(windows, test))]
fn is_windows_system_root_dir(name: &str) -> bool {
    matches!(
        name.to_ascii_lowercase().as_str(),
        "windows" | "users" | "program files" | "program files (x86)" | "programdata"
    )
}

/// Why a folder was refused as a workspace, in words.
pub fn too_broad_workspace_message(path: &Path) -> String {
    format!(
        "\"{}\" is too broad to work in (it is the whole disk, a top-level folder or your home folder). Choose the project's folder.",
        path.display()
    )
}

/// Check, apply, or revert `patch` inside `workspace`.
pub fn run_patch(workspace: &Path, patch: &str, mode: PatchMode) -> Result<PatchReport> {
    if patch.trim().is_empty() {
        bail!("patch ว่าง");
    }
    let patch = normalize_patch(patch);
    let strip = strip_level(&patch);

    let files = parse_numstat(&git_apply(workspace, &patch, strip, &["--numstat"])?.stdout);
    if files.is_empty() {
        bail!("ไม่พบการแก้ไขไฟล์ใน diff นี้ (ต้องเป็น unified diff ที่มี ---/+++ และ @@)");
    }

    let mut args: Vec<&str> = Vec::new();
    if mode == PatchMode::Revert {
        args.push("--reverse");
    }
    if mode == PatchMode::Check {
        args.push("--check");
    }
    let out = git_apply(workspace, &patch, strip, &args)?;
    Ok(PatchReport {
        mode,
        ok: out.success,
        files,
        message: out.stderr.trim().to_string(),
    })
}

struct GitOutput {
    success: bool,
    stdout: String,
    stderr: String,
}

fn git_apply(workspace: &Path, patch: &str, strip: u8, extra: &[&str]) -> Result<GitOutput> {
    let mut cmd = crate::platform::std_command("git");
    cmd.arg("apply")
        // model-written hunks often have wrong line counts in their @@ headers
        .arg("--recount")
        .arg("--whitespace=nowarn")
        .arg(format!("-p{strip}"))
        .args(extra)
        .arg("-")
        .current_dir(workspace)
        // Paths in the patch are relative to the workspace. If the workspace is a
        // subfolder of a repo, stop git from treating them as relative to the repo root.
        .env(
            "GIT_CEILING_DIRECTORIES",
            workspace.parent().unwrap_or(workspace),
        )
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    let mut child = cmd
        .spawn()
        .context("เรียก git ไม่ได้ — ต้องติดตั้ง git เพื่อใช้ Apply")?;
    child
        .stdin
        .take()
        .context("ส่ง patch ให้ git ไม่ได้")?
        .write_all(patch.as_bytes())?;
    let output = child.wait_with_output()?;
    Ok(GitOutput {
        success: output.status.success(),
        stdout: String::from_utf8_lossy(&output.stdout).into_owned(),
        stderr: String::from_utf8_lossy(&output.stderr).into_owned(),
    })
}

/// Models sometimes wrap or trim diffs; git needs a trailing newline and no CRLF.
fn normalize_patch(patch: &str) -> String {
    let mut out = patch.replace("\r\n", "\n");
    if !out.ends_with('\n') {
        out.push('\n');
    }
    out
}

/// `-p1` for `--- a/x` / `+++ b/x` diffs (the usual git style), `-p0` when the model wrote
/// plain paths like `--- src/x.rs`.
fn strip_level(patch: &str) -> u8 {
    let headers: Vec<&str> = patch
        .lines()
        .filter_map(|l| l.strip_prefix("--- ").or_else(|| l.strip_prefix("+++ ")))
        .map(|p| p.split('\t').next().unwrap_or(p).trim())
        .filter(|p| *p != "/dev/null")
        .collect();
    let prefixed = !headers.is_empty()
        && headers
            .iter()
            .all(|p| p.starts_with("a/") || p.starts_with("b/"));
    if prefixed { 1 } else { 0 }
}

fn parse_numstat(stdout: &str) -> Vec<PatchFileStat> {
    stdout
        .lines()
        .filter_map(|line| {
            let mut parts = line.splitn(3, '\t');
            let added = parts.next()?.parse().unwrap_or(0);
            let removed = parts.next()?.parse().unwrap_or(0);
            let path = parts.next()?.to_string();
            Some(PatchFileStat {
                path,
                added,
                removed,
            })
        })
        .collect()
}

/// Instructions added to the system prompt when a workspace is set, so changes come back
/// as reviewable diffs instead of the CLI trying (and failing) to write files itself.
pub fn workspace_prompt(workspace: &Path) -> String {
    format!(
        "# Workspace\n\
         The user's project folder is `{}`. You can read files there, but you must NOT \
         create, edit or delete files yourself; write tools are blocked here.\n\
         When a change is needed, reply with a unified diff in a ```diff fenced block so \
         the user can review it and click Apply:\n\
         - one block may contain several files\n\
         - use `--- a/<path>` and `+++ b/<path>` with paths relative to the workspace root \
         (use `--- /dev/null` for a new file)\n\
         - include `@@` hunk headers and 3 lines of unchanged context around each change\n\
         - copy context lines exactly from the current file\n\
         Briefly explain the change before the diff.",
        workspace.display()
    )
}

/// For agents that can ask the user before writing (Claude Code with a permission UI):
/// they edit files directly, and each write or command shows an Allow / Deny prompt.
pub fn workspace_prompt_with_permissions(workspace: &Path) -> String {
    format!(
        "# Workspace\n\
         The user's project folder is `{}`. You may read, create and edit files there and run \
         commands. Each file write and command shows the user an Allow / Deny prompt first, so \
         keep changes focused and say briefly what you are about to do before each one. If the \
         user denies an action, don't retry it; explain or suggest an alternative instead.",
        workspace.display()
    )
}

#[cfg(test)]
mod broad_workspace_tests {
    use super::*;

    #[test]
    fn root_top_level_and_home_are_too_broad() {
        assert!(is_too_broad_workspace(Path::new("/")));
        assert!(is_too_broad_workspace(Path::new("/usr")));
        assert!(is_too_broad_workspace(Path::new("/Users")));
        if let Some(home) = directories::BaseDirs::new().map(|b| b.home_dir().to_path_buf()) {
            assert!(is_too_broad_workspace(&home));
            assert!(!is_too_broad_workspace(&home.join("projects/app")));
        }
        let project = std::env::temp_dir().join("omegaz-broad-check");
        std::fs::create_dir_all(&project).unwrap();
        assert!(!is_too_broad_workspace(&project));
        assert!(resolve_workspace("/").is_err());
        assert!(too_broad_workspace_message(Path::new("/")).contains("too broad"));
    }

    #[test]
    fn windows_system_root_dirs_are_distinguished_from_project_dirs() {
        for sys in [
            "Windows",
            "Users",
            "Program Files",
            "Program Files (x86)",
            "ProgramData",
            "windows",
        ] {
            assert!(is_windows_system_root_dir(sys), "{sys} should be blocked");
        }
        for proj in ["my-project", "dev", "src", "work"] {
            assert!(
                !is_windows_system_root_dir(proj),
                "{proj} should be allowed"
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    fn temp_ws(tag: &str) -> PathBuf {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let dir = std::env::temp_dir().join(format!("omegaz-patch-{tag}-{nanos}"));
        fs::create_dir_all(dir.join("src")).unwrap();
        fs::write(dir.join("src/lib.rs"), "fn a() {}\nfn b() {}\nfn c() {}\n").unwrap();
        crate::platform::canonicalize_clean(&dir).unwrap()
    }

    const EDIT: &str = "--- a/src/lib.rs\n+++ b/src/lib.rs\n@@ -1,3 +1,3 @@\n fn a() {}\n-fn b() {}\n+fn b() { println!(\"hi\"); }\n fn c() {}\n";

    #[test]
    fn check_apply_and_revert_roundtrip() {
        let ws = temp_ws("roundtrip");
        let check = run_patch(&ws, EDIT, PatchMode::Check).unwrap();
        assert!(check.ok, "{}", check.message);
        assert_eq!(
            check.files,
            vec![PatchFileStat {
                path: "src/lib.rs".into(),
                added: 1,
                removed: 1
            }]
        );
        assert!(
            fs::read_to_string(ws.join("src/lib.rs"))
                .unwrap()
                .contains("fn b() {}"),
            "check must not write"
        );

        assert!(run_patch(&ws, EDIT, PatchMode::Apply).unwrap().ok);
        assert!(
            fs::read_to_string(ws.join("src/lib.rs"))
                .unwrap()
                .contains("println")
        );

        assert!(run_patch(&ws, EDIT, PatchMode::Revert).unwrap().ok);
        assert_eq!(
            fs::read_to_string(ws.join("src/lib.rs")).unwrap(),
            "fn a() {}\nfn b() {}\nfn c() {}\n"
        );
        let _ = fs::remove_dir_all(&ws);
    }

    #[test]
    fn wrong_hunk_counts_and_missing_prefixes_still_apply() {
        let ws = temp_ws("lenient");
        // header says 9 lines (wrong) and paths have no a/ b/ prefix
        let patch = "--- src/lib.rs\n+++ src/lib.rs\n@@ -1,9 +1,9 @@\n fn a() {}\n-fn b() {}\n+fn bee() {}\n fn c() {}";
        let r = run_patch(&ws, patch, PatchMode::Apply).unwrap();
        assert!(r.ok, "{}", r.message);
        assert!(
            fs::read_to_string(ws.join("src/lib.rs"))
                .unwrap()
                .contains("fn bee()")
        );
        let _ = fs::remove_dir_all(&ws);
    }

    #[test]
    fn new_file_is_created() {
        let ws = temp_ws("newfile");
        let patch = "--- /dev/null\n+++ b/docs/notes.md\n@@ -0,0 +1,2 @@\n+# Notes\n+hello\n";
        let r = run_patch(&ws, patch, PatchMode::Apply).unwrap();
        assert!(r.ok, "{}", r.message);
        assert_eq!(
            fs::read_to_string(ws.join("docs/notes.md")).unwrap(),
            "# Notes\nhello\n"
        );
        let _ = fs::remove_dir_all(&ws);
    }

    #[test]
    fn mismatched_context_fails_without_changing_anything() {
        let ws = temp_ws("conflict");
        let patch = "--- a/src/lib.rs\n+++ b/src/lib.rs\n@@ -1,3 +1,3 @@\n fn x() {}\n-fn y() {}\n+fn z() {}\n fn w() {}\n";
        let r = run_patch(&ws, patch, PatchMode::Check).unwrap();
        assert!(!r.ok);
        assert!(r.message.contains("src/lib.rs"), "{}", r.message);
        assert!(!run_patch(&ws, patch, PatchMode::Apply).unwrap().ok);
        assert_eq!(
            fs::read_to_string(ws.join("src/lib.rs")).unwrap(),
            "fn a() {}\nfn b() {}\nfn c() {}\n"
        );
        let _ = fs::remove_dir_all(&ws);
    }

    #[test]
    fn paths_outside_the_workspace_are_refused() {
        let ws = temp_ws("escape");
        let patch = "--- /dev/null\n+++ b/../escaped.txt\n@@ -0,0 +1 @@\n+nope\n";
        let r = run_patch(&ws, patch, PatchMode::Apply);
        let refused = match r {
            Ok(report) => !report.ok,
            Err(_) => true,
        };
        assert!(refused);
        assert!(!ws.parent().unwrap().join("escaped.txt").exists());
        let _ = fs::remove_dir_all(&ws);
    }

    #[test]
    fn workspace_inside_a_repo_uses_workspace_relative_paths() {
        let repo = temp_ws("repo");
        crate::platform::std_command("git")
            .args(["init", "-q"])
            .current_dir(&repo)
            .status()
            .unwrap();
        let sub = repo.join("src");
        // path relative to the subfolder, not the repo root
        let patch = "--- a/lib.rs\n+++ b/lib.rs\n@@ -1,3 +1,3 @@\n fn a() {}\n-fn b() {}\n+fn bb() {}\n fn c() {}\n";
        let r = run_patch(&sub, patch, PatchMode::Apply).unwrap();
        assert!(r.ok, "{}", r.message);
        assert!(
            fs::read_to_string(sub.join("lib.rs"))
                .unwrap()
                .contains("fn bb()")
        );
        let _ = fs::remove_dir_all(&repo);
    }

    #[test]
    fn resolve_workspace_validates() {
        let ws = temp_ws("resolve");
        assert_eq!(resolve_workspace(ws.to_str().unwrap()).unwrap(), ws);
        assert!(resolve_workspace("").is_err());
        assert!(resolve_workspace(ws.join("src/lib.rs").to_str().unwrap()).is_err());
        assert!(resolve_workspace("/definitely/not/here").is_err());
        let _ = fs::remove_dir_all(&ws);
    }
}
