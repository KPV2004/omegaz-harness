//! Cowork sandbox: the agent works on a private copy of the workspace, and the user
//! reviews the resulting changeset file by file before anything touches the real folder.
//!
//! Layout under `<root>` (e.g. `~/.omegaz/cowork/sandboxes/<task id>`):
//! - `work/` — the copy the agent edits (its cwd)
//! - `git/`  — a private bare repo tracking `work/` against a baseline commit. It lives
//!   outside `work/`, so the agent never sees or disturbs it, and the user's own `.git`
//!   is never touched.
//!
//! The copy (not a git worktree) also captures uncommitted edits and works for folders
//! that aren't repos or have no commits. In a git repo only tracked + untracked,
//! non-ignored files are copied.
//!
//! Reviewing: `accept_file` applies that file's diff to the real workspace (`git apply`,
//! so a file that changed meanwhile is reported as a conflict instead of clobbered),
//! then commits it into the private baseline so it leaves the changeset.
//! `reject_file` restores the baseline version inside the sandbox.

use std::fs;
use std::io::Write;
use std::path::{Component, Path, PathBuf};
use std::process::{Output, Stdio};

use anyhow::{Context, Result, bail};
use serde::{Deserialize, Serialize};

/// Refuse to copy workspaces larger than this.
const MAX_FILES: usize = 50_000;
const MAX_BYTES: u64 = 1024 * 1024 * 1024;
/// Diff text sent to the UI per file.
const MAX_DIFF_BYTES: usize = 200 * 1024;
/// For folders that aren't git repos: never copied, and ignored in the changeset.
const DEFAULT_EXCLUDES: &[&str] = &[
    ".git",
    "node_modules",
    "target",
    "dist",
    "build",
    ".venv",
    "venv",
    "__pycache__",
    ".DS_Store",
    ".next",
    ".cache",
];

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SandboxInfo {
    /// root holding `work/` and `git/`
    pub root: String,
    /// the folder the agent works in
    pub work_dir: String,
    pub files: usize,
    pub bytes: u64,
    /// the workspace was a git repo (copied tracked + untracked, non-ignored files)
    pub from_git: bool,
    pub created_at: i64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ChangeKind {
    Added,
    Modified,
    Deleted,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FileChange {
    pub path: String,
    pub kind: ChangeKind,
    pub added: u32,
    pub removed: u32,
    pub binary: bool,
    /// unified diff (may be truncated for display; see `truncated`)
    pub diff: String,
    pub truncated: bool,
}

/// One `@@` hunk of a file's diff.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DiffHunk {
    pub index: usize,
    /// the `@@ -a,b +c,d @@ …` line
    pub header: String,
    /// the hunk including its header, as it goes into a patch
    pub text: String,
    pub added: u32,
    pub removed: u32,
}

/// A single-file unified diff split into its header (`diff --git`, `---`, `+++`…) and
/// its hunks.
fn split_patch(patch: &str) -> (String, Vec<DiffHunk>) {
    let mut header = String::new();
    let mut hunks: Vec<DiffHunk> = Vec::new();
    for line in patch.split_inclusive('\n') {
        if line.starts_with("@@") {
            hunks.push(DiffHunk {
                index: hunks.len(),
                header: line.trim_end().to_string(),
                text: String::new(),
                added: 0,
                removed: 0,
            });
        }
        match hunks.last_mut() {
            None => header.push_str(line),
            Some(h) => {
                if line.starts_with('+') {
                    h.added += 1;
                } else if line.starts_with('-') {
                    h.removed += 1;
                }
                h.text.push_str(line);
            }
        }
    }
    (header, hunks)
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "result", rename_all = "snake_case")]
pub enum AcceptOutcome {
    Applied,
    /// The real file changed since the sandbox was made; nothing was written.
    Conflict {
        message: String,
    },
}

pub struct Sandbox {
    root: PathBuf,
}

impl Sandbox {
    pub fn at(root: impl Into<PathBuf>) -> Self {
        Self { root: root.into() }
    }

    pub fn work_dir(&self) -> PathBuf {
        self.root.join("work")
    }

    fn git_dir(&self) -> PathBuf {
        self.root.join("git")
    }

    pub fn exists(&self) -> bool {
        self.work_dir().is_dir() && self.git_dir().is_dir()
    }

    /// Hide an input folder (e.g. copied attachments) from the sandbox changeset.
    pub fn add_exclude(&self, pattern: &str) -> Result<()> {
        let info = self.git_dir().join("info");
        fs::create_dir_all(&info)?;
        let exclude = info.join("exclude");
        let mut text = fs::read_to_string(&exclude).unwrap_or_default();
        if !text.lines().any(|line| line.trim() == pattern) {
            if !text.is_empty() && !text.ends_with('\n') {
                text.push('\n');
            }
            text.push_str(pattern);
            text.push('\n');
            fs::write(&exclude, text)?;
        }
        Ok(())
    }

    /// Copy `workspace` into a fresh sandbox and record the baseline.
    pub fn create(&self, workspace: &Path) -> Result<SandboxInfo> {
        if !workspace.is_dir() {
            bail!("ไม่พบโฟลเดอร์ workspace {}", workspace.display());
        }
        // never copy the whole disk or the home folder
        if crate::patch::is_too_broad_workspace(workspace) {
            bail!("{}", crate::patch::too_broad_workspace_message(workspace));
        }
        if self.root.exists() {
            fs::remove_dir_all(&self.root)
                .with_context(|| format!("ลบ sandbox เก่าไม่ได้: {}", self.root.display()))?;
        }
        let work = self.work_dir();
        fs::create_dir_all(&work)?;

        let (files, from_git) = list_source_files(workspace)?;
        let mut bytes = 0u64;
        let mut copied = 0usize;
        for rel in &files {
            let src = workspace.join(rel);
            let Ok(meta) = fs::symlink_metadata(&src) else {
                continue; // tracked but deleted on disk
            };
            let dest = work.join(rel);
            if let Some(parent) = dest.parent() {
                fs::create_dir_all(parent)?;
            }
            if meta.file_type().is_symlink() {
                #[cfg(unix)]
                {
                    let target = fs::read_link(&src)?;
                    let _ = std::os::unix::fs::symlink(target, &dest);
                }
                #[cfg(windows)]
                {
                    if let Ok(target) = fs::read_link(&src) {
                        let linked = if src.is_dir() {
                            std::os::windows::fs::symlink_dir(&target, &dest)
                        } else {
                            std::os::windows::fs::symlink_file(&target, &dest)
                        };
                        if linked.is_err() && src.is_file() {
                            let _ = fs::copy(&src, &dest);
                        }
                    } else if src.is_file() {
                        let _ = fs::copy(&src, &dest);
                    }
                }
                continue;
            }
            if !meta.is_file() {
                continue;
            }
            bytes += meta.len();
            if bytes > MAX_BYTES {
                let _ = fs::remove_dir_all(&self.root);
                bail!(
                    "workspace ใหญ่เกิน {} MB สำหรับ sandbox — ปิด sandbox หรือเลือกโฟลเดอร์ย่อย",
                    MAX_BYTES / 1024 / 1024
                );
            }
            fs::copy(&src, &dest).with_context(|| format!("คัดลอก {} ไม่ได้", src.display()))?;
            copied += 1;
        }

        let git = self.git_dir();
        run_git(
            None,
            &["init", "-q", "--bare", &git.to_string_lossy()],
            None,
        )?;
        if !from_git {
            let exclude = git.join("info").join("exclude");
            fs::create_dir_all(exclude.parent().expect("info dir"))?;
            fs::write(&exclude, DEFAULT_EXCLUDES.join("\n") + "\n")?;
        }
        self.git(&["add", "-A"])?;
        self.git(&["commit", "-q", "--allow-empty", "-m", "omegaZ baseline"])?;

        Ok(SandboxInfo {
            root: self.root.to_string_lossy().into_owned(),
            work_dir: work.to_string_lossy().into_owned(),
            files: copied,
            bytes,
            from_git,
            created_at: now_secs(),
        })
    }

    /// Everything the agent changed that hasn't been accepted or rejected yet.
    pub fn changes(&self) -> Result<Vec<FileChange>> {
        self.git(&["add", "-A"])?;
        let status = self.git(&[
            "diff",
            "--cached",
            "--no-renames",
            "--name-status",
            "-z",
            "HEAD",
        ])?;
        let numstat = self.git(&[
            "diff",
            "--cached",
            "--no-renames",
            "--numstat",
            "-z",
            "HEAD",
        ])?;

        let mut kinds: Vec<(String, ChangeKind)> = Vec::new();
        let fields: Vec<&str> = std::str::from_utf8(&status.stdout)
            .unwrap_or_default()
            .split('\0')
            .filter(|s| !s.is_empty())
            .collect();
        for pair in fields.chunks(2) {
            if let [code, path] = pair {
                let kind = match code.chars().next() {
                    Some('A') => ChangeKind::Added,
                    Some('D') => ChangeKind::Deleted,
                    _ => ChangeKind::Modified,
                };
                kinds.push((path.to_string(), kind));
            }
        }

        // numstat -z: "added\tremoved\tpath\0"
        let mut stats = std::collections::HashMap::new();
        for rec in std::str::from_utf8(&numstat.stdout)
            .unwrap_or_default()
            .split('\0')
            .filter(|s| !s.is_empty())
        {
            let mut parts = rec.splitn(3, '\t');
            let (a, r, p) = (parts.next(), parts.next(), parts.next());
            if let (Some(a), Some(r), Some(p)) = (a, r, p) {
                stats.insert(p.to_string(), (a.parse().ok(), r.parse().ok()));
            }
        }

        let mut out = Vec::with_capacity(kinds.len());
        for (path, kind) in kinds {
            let (added, removed) = stats.get(&path).copied().unwrap_or((None, None));
            let binary = added.is_none() && removed.is_none() && stats.contains_key(&path);
            let raw = self.file_patch(&path)?;
            let truncated = raw.len() > MAX_DIFF_BYTES;
            let shown = &raw[..raw.len().min(MAX_DIFF_BYTES)];
            out.push(FileChange {
                diff: if binary {
                    String::new()
                } else {
                    String::from_utf8_lossy(shown).into_owned()
                },
                truncated,
                path,
                kind,
                added: added.unwrap_or(0),
                removed: removed.unwrap_or(0),
                binary,
            });
        }
        out.sort_by(|a, b| a.path.cmp(&b.path));
        Ok(out)
    }

    /// Full git patch (binary-safe) for one changed file, against the baseline.
    fn file_patch(&self, path: &str) -> Result<Vec<u8>> {
        let out = self.git(&[
            "diff",
            "--cached",
            "--no-renames",
            "--binary",
            "--full-index",
            "HEAD",
            "--",
            path,
        ])?;
        Ok(out.stdout)
    }

    fn ensure_changed(&self, path: &str) -> Result<FileChange> {
        validate_rel_path(path)?;
        self.changes()?
            .into_iter()
            .find(|c| c.path == path)
            .with_context(|| format!("{path} ไม่ได้อยู่ในรายการที่เปลี่ยน"))
    }

    /// Apply this file's change to the real workspace. With `overwrite`, a conflicting
    /// real file is replaced by the sandbox version (or deleted) instead.
    pub fn accept_file(
        &self,
        workspace: &Path,
        path: &str,
        overwrite: bool,
    ) -> Result<AcceptOutcome> {
        let change = self.ensure_changed(path)?;
        let patch = self.file_patch(path)?;

        let check = git_apply(workspace, &patch, true)?;
        if check.status.success() {
            let applied = git_apply(workspace, &patch, false)?;
            if !applied.status.success() {
                bail!(
                    "git apply ล้มเหลว: {}",
                    String::from_utf8_lossy(&applied.stderr).trim()
                );
            }
        } else if overwrite {
            let real = workspace.join(path);
            match change.kind {
                ChangeKind::Deleted => {
                    if real.exists() {
                        fs::remove_file(&real)?;
                    }
                }
                _ => {
                    if let Some(parent) = real.parent() {
                        fs::create_dir_all(parent)?;
                    }
                    fs::copy(self.work_dir().join(path), &real)?;
                }
            }
        } else {
            return Ok(AcceptOutcome::Conflict {
                message: String::from_utf8_lossy(&check.stderr).trim().to_string(),
            });
        }

        // fold it into the baseline so it leaves the changeset
        self.git(&[
            "commit",
            "-q",
            "--allow-empty",
            "-m",
            &format!("accept {path}"),
            "--",
            path,
        ])?;
        Ok(AcceptOutcome::Applied)
    }

    /// Throw this file's change away (restore the baseline copy in the sandbox).
    pub fn reject_file(&self, path: &str) -> Result<()> {
        let change = self.ensure_changed(path)?;
        match change.kind {
            ChangeKind::Added => {
                self.git(&["rm", "-q", "--cached", "--", path])?;
                let file = self.work_dir().join(path);
                if file.exists() {
                    fs::remove_file(file)?;
                }
            }
            _ => {
                self.git(&["checkout", "HEAD", "--", path])?;
            }
        }
        Ok(())
    }

    /// The hunks of one changed file's diff, for applying part of it. Binary files have
    /// none (they can only be applied whole).
    pub fn file_hunks(&self, path: &str) -> Result<Vec<DiffHunk>> {
        let change = self.ensure_changed(path)?;
        if change.binary {
            return Ok(Vec::new());
        }
        let patch = String::from_utf8_lossy(&self.file_patch(path)?).into_owned();
        Ok(split_patch(&patch).1)
    }

    /// Apply only some hunks of a file to `workspace` (indices from [`Self::file_hunks`]).
    /// The applied hunks are folded into the baseline, so Review keeps showing the rest.
    /// All hunks selected = [`Self::accept_file`].
    ///
    /// Nothing is half-done: the new baseline is prepared first, then the workspace is
    /// patched, and only then does the baseline move.
    pub fn accept_hunks(
        &self,
        workspace: &Path,
        path: &str,
        indices: &[usize],
    ) -> Result<AcceptOutcome> {
        let change = self.ensure_changed(path)?;
        if change.binary {
            bail!("{path} is binary: it can only be applied whole");
        }
        let patch = String::from_utf8_lossy(&self.file_patch(path)?).into_owned();
        let (header, hunks) = split_patch(&patch);
        let mut wanted: Vec<usize> = indices.to_vec();
        wanted.sort_unstable();
        wanted.dedup();
        if wanted.is_empty() || wanted.iter().any(|i| *i >= hunks.len()) {
            bail!(
                "pick hunks between 0 and {} for {path}",
                hunks.len().saturating_sub(1)
            );
        }
        if wanted.len() == hunks.len() {
            return self.accept_file(workspace, path, false);
        }
        let mut partial = header;
        for i in &wanted {
            partial.push_str(&hunks[*i].text);
        }

        let check = git_apply(workspace, partial.as_bytes(), true)?;
        if !check.status.success() {
            return Ok(AcceptOutcome::Conflict {
                message: String::from_utf8_lossy(&check.stderr).trim().to_string(),
            });
        }

        // the new baseline: HEAD + these hunks, built in a throwaway index
        let index = self.git_dir().join("omegaz-partial-index");
        let _ = fs::remove_file(&index);
        let commit = (|| -> Result<String> {
            self.git_with_index(&index, &["read-tree", "HEAD"], None)?;
            self.git_with_index(
                &index,
                &["apply", "--cached", "-"],
                Some(partial.as_bytes()),
            )?;
            let tree = self.git_with_index(&index, &["write-tree"], None)?;
            let tree = String::from_utf8_lossy(&tree.stdout).trim().to_string();
            let message = format!("accept part of {path}");
            let commit = self.git_with_index(
                &index,
                &["commit-tree", &tree, "-p", "HEAD", "-m", &message],
                None,
            )?;
            Ok(String::from_utf8_lossy(&commit.stdout).trim().to_string())
        })();
        let _ = fs::remove_file(&index);
        let commit = commit?;

        let applied = git_apply(workspace, partial.as_bytes(), false)?;
        if !applied.status.success() {
            bail!(
                "git apply ล้มเหลว: {}",
                String::from_utf8_lossy(&applied.stderr).trim()
            );
        }
        self.git(&["update-ref", "HEAD", &commit])?;
        Ok(AcceptOutcome::Applied)
    }

    /// A file as it was when the sandbox was created (the baseline commit), or `None`
    /// when it didn't exist then. For the Files tab's diff view.
    pub fn baseline_file(&self, rel: &str) -> Result<Option<Vec<u8>>> {
        let rel = crate::dev_tools::safe_relative(&self.work_dir(), rel)?;
        let spec = format!(
            "HEAD:{}",
            rel.components()
                .map(|c| c.as_os_str().to_string_lossy())
                .collect::<Vec<_>>()
                .join("/")
        );
        // `git show` fails for a path the baseline doesn't have: a file added since
        Ok(self.git(&["show", &spec]).ok().map(|out| out.stdout))
    }

    pub fn remove(&self) -> Result<()> {
        if self.root.exists() {
            fs::remove_dir_all(&self.root)
                .with_context(|| format!("ลบ sandbox ไม่ได้: {}", self.root.display()))?;
        }
        Ok(())
    }

    fn git(&self, args: &[&str]) -> Result<Output> {
        let git_dir = self.git_dir();
        let work = self.work_dir();
        let hooks_empty = git_dir.join("hooks-empty");
        let _ = fs::create_dir_all(&hooks_empty);
        let mut full: Vec<String> = vec![
            format!("--git-dir={}", git_dir.display()),
            format!("--work-tree={}", work.display()),
            "-c".into(),
            "core.quotepath=off".into(),
            "-c".into(),
            "core.autocrlf=false".into(),
            "-c".into(),
            "user.name=omegaZ".into(),
            "-c".into(),
            "user.email=omegaz@localhost".into(),
            "-c".into(),
            "commit.gpgsign=false".into(),
            "-c".into(),
            format!("core.hooksPath={}", hooks_empty.display()),
        ];
        full.extend(args.iter().map(|s| s.to_string()));
        let refs: Vec<&str> = full.iter().map(String::as_str).collect();
        run_git(Some(&work), &refs, None)
    }

    /// `git` on the sandbox repo with stdin and a separate index file.
    fn git_with_index(&self, index: &Path, args: &[&str], stdin: Option<&[u8]>) -> Result<Output> {
        let git_dir = self.git_dir();
        let work = self.work_dir();
        let mut full: Vec<String> = vec![
            format!("--git-dir={}", git_dir.display()),
            format!("--work-tree={}", work.display()),
            "-c".into(),
            "core.quotepath=off".into(),
            "-c".into(),
            "user.name=omegaZ".into(),
            "-c".into(),
            "user.email=omegaz@localhost".into(),
        ];
        full.extend(args.iter().map(|s| s.to_string()));
        let refs: Vec<&str> = full.iter().map(String::as_str).collect();
        run_git_env(Some(&work), &refs, stdin, &[("GIT_INDEX_FILE", index)])
    }
}

fn now_secs() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

fn validate_rel_path(path: &str) -> Result<()> {
    let p = Path::new(path);
    if path.is_empty()
        || p.is_absolute()
        || p.components().any(|c| !matches!(c, Component::Normal(_)))
    {
        bail!("path ไม่ถูกต้อง: {path}");
    }
    Ok(())
}

fn run_git(cwd: Option<&Path>, args: &[&str], stdin: Option<&[u8]>) -> Result<Output> {
    run_git_env(cwd, args, stdin, &[])
}

fn run_git_env(
    cwd: Option<&Path>,
    args: &[&str],
    stdin: Option<&[u8]>,
    envs: &[(&str, &Path)],
) -> Result<Output> {
    let mut cmd = crate::platform::std_command("git");
    cmd.args(args)
        .env("GIT_TERMINAL_PROMPT", "0")
        .envs(envs.iter().map(|(k, v)| (*k, *v)))
        .stdin(if stdin.is_some() {
            Stdio::piped()
        } else {
            Stdio::null()
        })
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    if let Some(dir) = cwd {
        cmd.current_dir(dir);
    }
    let mut child = cmd
        .spawn()
        .context("เรียก git ไม่ได้ — ต้องติดตั้ง git เพื่อใช้ sandbox")?;
    if let Some(input) = stdin {
        child.stdin.take().context("stdin")?.write_all(input)?;
    }
    let out = child.wait_with_output()?;
    if !out.status.success() {
        bail!(
            "git {} ล้มเหลว: {}",
            args.iter()
                .find(|a| !a.starts_with('-') && !a.contains('='))
                .unwrap_or(&""),
            String::from_utf8_lossy(&out.stderr).trim()
        );
    }
    Ok(out)
}

/// `git apply [--check]` a patch inside `workspace`; returns the raw output (no bail).
fn git_apply(workspace: &Path, patch: &[u8], check: bool) -> Result<Output> {
    let mut cmd = crate::platform::std_command("git");
    cmd.arg("apply").arg("--whitespace=nowarn").arg("-p1");
    if check {
        cmd.arg("--check");
    }
    cmd.arg("-")
        .current_dir(workspace)
        // paths are relative to the workspace even when it's inside a bigger repo
        .env(
            "GIT_CEILING_DIRECTORIES",
            workspace.parent().unwrap_or(workspace),
        )
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    let mut child = cmd.spawn().context("เรียก git ไม่ได้")?;
    child.stdin.take().context("stdin")?.write_all(patch)?;
    Ok(child.wait_with_output()?)
}

/// Files to copy, relative to `workspace`: git's view (tracked + untracked, minus
/// ignored) when it's inside a repo, else a walk skipping [`DEFAULT_EXCLUDES`].
fn list_source_files(workspace: &Path) -> Result<(Vec<PathBuf>, bool)> {
    let git = crate::platform::std_command("git")
        .args([
            "ls-files",
            "-z",
            "--cached",
            "--others",
            "--exclude-standard",
        ])
        .current_dir(workspace)
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .output();
    if let Ok(out) = git
        && out.status.success()
    {
        let mut files: Vec<PathBuf> = out
            .stdout
            .split(|b| *b == 0)
            .filter(|s| !s.is_empty())
            .map(|s| PathBuf::from(String::from_utf8_lossy(s).into_owned()))
            .collect();
        files.sort();
        files.dedup();
        if files.len() > MAX_FILES {
            bail!("workspace มีไฟล์มากเกิน {MAX_FILES} ไฟล์สำหรับ sandbox");
        }
        return Ok((files, true));
    }

    let mut files = Vec::new();
    walk(workspace, Path::new(""), &mut files)?;
    Ok((files, false))
}

fn walk(root: &Path, rel: &Path, out: &mut Vec<PathBuf>) -> Result<()> {
    let dir = root.join(rel);
    let entries = fs::read_dir(&dir).with_context(|| format!("can't read {}", dir.display()))?;
    for entry in entries {
        let entry = entry?;
        let name = entry.file_name();
        let name_str = name.to_string_lossy();
        if DEFAULT_EXCLUDES.contains(&name_str.as_ref()) {
            continue;
        }
        let child = rel.join(&name);
        let ft = entry.file_type()?;
        if ft.is_dir() {
            walk(root, &child, out)?;
        } else {
            out.push(child);
            if out.len() > MAX_FILES {
                bail!("workspace มีไฟล์มากเกิน {MAX_FILES} ไฟล์สำหรับ sandbox");
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp(tag: &str) -> PathBuf {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let d = std::env::temp_dir().join(format!("omegaz-sbx-{tag}-{nanos}"));
        fs::create_dir_all(&d).unwrap();
        d
    }

    fn setup(tag: &str) -> (PathBuf, Sandbox) {
        let ws = temp(tag);
        fs::write(ws.join("keep.txt"), "one\ntwo\nthree\n").unwrap();
        fs::write(ws.join("edit.txt"), "alpha\nbeta\ngamma\n").unwrap();
        fs::write(ws.join("gone.txt"), "bye\n").unwrap();
        fs::create_dir_all(ws.join("node_modules/x")).unwrap();
        fs::write(ws.join("node_modules/x/index.js"), "junk").unwrap();
        let sb = Sandbox::at(temp(&format!("{tag}-sb")));
        (ws, sb)
    }

    #[test]
    fn accept_hunks_applies_part_and_review_keeps_the_rest() {
        let ws = temp("hunks-ws");
        let original: String = (1..=40).map(|i| format!("line {i}\n")).collect();
        fs::write(ws.join("f.txt"), &original).unwrap();
        let sbx = Sandbox::at(temp("hunks-sbx"));
        sbx.create(&ws).unwrap();
        // two far-apart edits: two hunks
        let edited = original
            .replace("line 3\n", "line 3 CHANGED\n")
            .replace("line 35\n", "line 35 CHANGED\n");
        fs::write(sbx.work_dir().join("f.txt"), &edited).unwrap();
        sbx.changes().unwrap();

        let hunks = sbx.file_hunks("f.txt").unwrap();
        assert_eq!(hunks.len(), 2);
        assert!(hunks[0].header.starts_with("@@"));
        assert_eq!((hunks[0].added, hunks[0].removed), (1, 1));

        assert_eq!(
            sbx.accept_hunks(&ws, "f.txt", &[0]).unwrap(),
            AcceptOutcome::Applied
        );
        let real = fs::read_to_string(ws.join("f.txt")).unwrap();
        assert!(real.contains("line 3 CHANGED") && !real.contains("line 35 CHANGED"));

        // Review still shows the other hunk only
        let left = sbx.changes().unwrap();
        assert_eq!(left.len(), 1);
        assert!(
            left[0].diff.contains("line 35 CHANGED") && !left[0].diff.contains("line 3 CHANGED")
        );
        assert_eq!(sbx.file_hunks("f.txt").unwrap().len(), 1);

        // the rest, by index 0 of what's left = the whole remaining file
        assert_eq!(
            sbx.accept_hunks(&ws, "f.txt", &[0]).unwrap(),
            AcceptOutcome::Applied
        );
        assert_eq!(fs::read_to_string(ws.join("f.txt")).unwrap(), edited);
        assert!(sbx.changes().unwrap().is_empty());
        assert!(
            sbx.accept_hunks(&ws, "f.txt", &[0]).is_err(),
            "nothing left to accept"
        );
    }

    #[test]
    fn accept_hunks_conflict_changes_nothing() {
        let ws = temp("hunks-conflict-ws");
        let original: String = (1..=40).map(|i| format!("line {i}\n")).collect();
        fs::write(ws.join("f.txt"), &original).unwrap();
        let sbx = Sandbox::at(temp("hunks-conflict-sbx"));
        sbx.create(&ws).unwrap();
        let edited = original
            .replace("line 3\n", "line 3 AGENT\n")
            .replace("line 35\n", "line 35 AGENT\n");
        fs::write(sbx.work_dir().join("f.txt"), &edited).unwrap();
        sbx.changes().unwrap();
        // the user changed the same line in the real project meanwhile
        fs::write(
            ws.join("f.txt"),
            original.replace("line 3\n", "line 3 USER\n"),
        )
        .unwrap();

        let out = sbx.accept_hunks(&ws, "f.txt", &[0]).unwrap();
        assert!(matches!(out, AcceptOutcome::Conflict { .. }));
        assert!(
            fs::read_to_string(ws.join("f.txt"))
                .unwrap()
                .contains("line 3 USER")
        );
        assert_eq!(
            sbx.file_hunks("f.txt").unwrap().len(),
            2,
            "baseline untouched"
        );
    }

    #[test]
    fn baseline_file_returns_the_original_or_none_for_new_files() {
        let ws = temp("baseline-ws");
        fs::write(ws.join("a.txt"), "original").unwrap();
        let sbx = Sandbox::at(temp("baseline-sbx"));
        sbx.create(&ws).unwrap();
        fs::write(sbx.work_dir().join("a.txt"), "changed").unwrap();
        fs::write(sbx.work_dir().join("new.txt"), "fresh").unwrap();
        assert_eq!(
            sbx.baseline_file("a.txt").unwrap().as_deref(),
            Some(&b"original"[..])
        );
        assert_eq!(sbx.baseline_file("new.txt").unwrap(), None);
        assert!(sbx.baseline_file("../escape").is_err());
    }

    #[test]
    fn added_exclude_hides_attachment_inputs_from_changeset() {
        let (ws, sb) = setup("exclude-att");
        sb.create(&ws).unwrap();
        sb.add_exclude(".omegaz/attachments/").unwrap();
        let dir = sb.work_dir().join(".omegaz/attachments");
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join("notes.md"), "input").unwrap();
        assert!(
            sb.changes().unwrap().is_empty(),
            "attachments must not show up as project changes"
        );
        let _ = fs::remove_dir_all(&ws);
        let _ = sb.remove();
    }

    #[test]
    fn copies_workspace_and_reports_changes() {
        let (ws, sb) = setup("changes");
        let info = sb.create(&ws).unwrap();
        assert!(!info.from_git);
        assert_eq!(info.files, 3, "node_modules is skipped");
        assert!(sb.changes().unwrap().is_empty());

        let work = sb.work_dir();
        fs::write(work.join("edit.txt"), "alpha\nBETA\ngamma\n").unwrap();
        fs::write(work.join("new.txt"), "fresh\n").unwrap();
        fs::remove_file(work.join("gone.txt")).unwrap();
        fs::create_dir_all(work.join("node_modules/y")).unwrap();
        fs::write(work.join("node_modules/y/a.js"), "ignored").unwrap();

        let changes = sb.changes().unwrap();
        let summary: Vec<(&str, ChangeKind, u32, u32)> = changes
            .iter()
            .map(|c| (c.path.as_str(), c.kind, c.added, c.removed))
            .collect();
        assert_eq!(
            summary,
            vec![
                ("edit.txt", ChangeKind::Modified, 1, 1),
                ("gone.txt", ChangeKind::Deleted, 0, 1),
                ("new.txt", ChangeKind::Added, 1, 0),
            ]
        );
        assert!(changes[0].diff.contains("+BETA"));
        // the real workspace is untouched
        assert_eq!(
            fs::read_to_string(ws.join("edit.txt")).unwrap(),
            "alpha\nbeta\ngamma\n"
        );
        let _ = fs::remove_dir_all(&ws);
        let _ = sb.remove();
    }

    #[test]
    fn accept_applies_to_workspace_and_reject_restores_sandbox() {
        let (ws, sb) = setup("review");
        sb.create(&ws).unwrap();
        let work = sb.work_dir();
        fs::write(work.join("edit.txt"), "alpha\nBETA\ngamma\n").unwrap();
        fs::write(work.join("new.txt"), "fresh\n").unwrap();
        fs::remove_file(work.join("gone.txt")).unwrap();
        fs::write(work.join("keep.txt"), "changed\n").unwrap();

        assert_eq!(
            sb.accept_file(&ws, "edit.txt", false).unwrap(),
            AcceptOutcome::Applied
        );
        assert_eq!(
            fs::read_to_string(ws.join("edit.txt")).unwrap(),
            "alpha\nBETA\ngamma\n"
        );
        assert_eq!(
            sb.accept_file(&ws, "new.txt", false).unwrap(),
            AcceptOutcome::Applied
        );
        assert_eq!(fs::read_to_string(ws.join("new.txt")).unwrap(), "fresh\n");
        assert_eq!(
            sb.accept_file(&ws, "gone.txt", false).unwrap(),
            AcceptOutcome::Applied
        );
        assert!(!ws.join("gone.txt").exists());

        sb.reject_file("keep.txt").unwrap();
        assert_eq!(
            fs::read_to_string(work.join("keep.txt")).unwrap(),
            "one\ntwo\nthree\n"
        );
        assert_eq!(
            fs::read_to_string(ws.join("keep.txt")).unwrap(),
            "one\ntwo\nthree\n"
        );

        assert!(sb.changes().unwrap().is_empty(), "everything reviewed");
        // unknown / escaping paths are refused
        assert!(sb.accept_file(&ws, "../etc/passwd", false).is_err());
        assert!(sb.reject_file("keep.txt").is_err());
        let _ = fs::remove_dir_all(&ws);
        let _ = sb.remove();
    }

    #[test]
    fn conflicting_real_file_is_reported_then_overwritten_on_request() {
        let (ws, sb) = setup("conflict");
        sb.create(&ws).unwrap();
        fs::write(sb.work_dir().join("edit.txt"), "alpha\nBETA\ngamma\n").unwrap();
        // the user edits the same lines meanwhile
        fs::write(ws.join("edit.txt"), "alpha\nbeta from user\ngamma\n").unwrap();

        match sb.accept_file(&ws, "edit.txt", false).unwrap() {
            AcceptOutcome::Conflict { .. } => {}
            other => panic!("expected conflict, got {other:?}"),
        }
        assert_eq!(
            fs::read_to_string(ws.join("edit.txt")).unwrap(),
            "alpha\nbeta from user\ngamma\n"
        );

        assert_eq!(
            sb.accept_file(&ws, "edit.txt", true).unwrap(),
            AcceptOutcome::Applied
        );
        assert_eq!(
            fs::read_to_string(ws.join("edit.txt")).unwrap(),
            "alpha\nBETA\ngamma\n"
        );
        assert!(sb.changes().unwrap().is_empty());
        let _ = fs::remove_dir_all(&ws);
        let _ = sb.remove();
    }

    #[test]
    fn git_workspace_copies_only_non_ignored_files() {
        let ws = temp("gitws");
        let ok = crate::platform::std_command("git")
            .args(["init", "-q"])
            .current_dir(&ws)
            .status()
            .unwrap();
        assert!(ok.success());
        fs::write(ws.join(".gitignore"), "secret.env\nout/\n").unwrap();
        fs::write(ws.join("src.rs"), "fn main() {}\n").unwrap();
        fs::write(ws.join("secret.env"), "TOKEN=x\n").unwrap();
        fs::create_dir_all(ws.join("out")).unwrap();
        fs::write(ws.join("out/build.bin"), "bin").unwrap();

        let sb = Sandbox::at(temp("gitws-sb"));
        let info = sb.create(&ws).unwrap();
        assert!(info.from_git);
        assert!(sb.work_dir().join("src.rs").exists());
        assert!(sb.work_dir().join(".gitignore").exists());
        assert!(!sb.work_dir().join("secret.env").exists());
        assert!(!sb.work_dir().join("out").exists());
        assert!(!sb.work_dir().join(".git").exists());
        // build output the agent creates is ignored via the copied .gitignore
        fs::create_dir_all(sb.work_dir().join("out")).unwrap();
        fs::write(sb.work_dir().join("out/x.bin"), "x").unwrap();
        assert!(sb.changes().unwrap().is_empty());
        let _ = fs::remove_dir_all(&ws);
        let _ = sb.remove();
    }
}
