//! Cowork's Files tab: browse, read and edit files of a task's working folder (the
//! sandbox copy, or the real workspace read-only before a sandbox exists).
//!
//! Every path is relative to the root and can't leave it (`..`, absolute paths
//! elsewhere and symlinks pointing out are refused). Writes carry the version the editor
//! loaded, so an edit never silently overwrites a change the agent made meanwhile.

use std::collections::hash_map::DefaultHasher;
use std::fs;
use std::hash::{Hash, Hasher};
use std::path::Path;

use anyhow::{Context, Result, bail};
use serde::{Deserialize, Serialize};

use crate::dev_tools::safe_relative;

/// Files larger than this open read-only as "too large".
pub const MAX_EDIT_BYTES: u64 = 1024 * 1024;
/// A folder listing stops after this many entries.
const MAX_ENTRIES: usize = 2_000;
/// Hidden from the tree: VCS data and heavy generated folders.
const HIDDEN: &[&str] = &[
    ".git",
    "node_modules",
    "target",
    ".venv",
    "venv",
    "__pycache__",
    ".DS_Store",
    ".next",
    ".cache",
];

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DirEntry {
    pub name: String,
    /// relative to the root, `/`-separated
    pub path: String,
    pub is_dir: bool,
    pub size: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FileContent {
    pub path: String,
    /// `None` for binary or too-large files
    pub content: Option<String>,
    pub binary: bool,
    pub too_large: bool,
    pub size: u64,
    /// opaque; pass it back to [`write_file`] to detect concurrent changes
    pub version: String,
}

/// The entries of one folder (`rel` = "" for the root): folders first, then files, by
/// name; `.gitignore`d and heavy generated folders left out.
pub fn list_dir(root: &Path, rel: &str) -> Result<Vec<DirEntry>> {
    let rel_path = if rel.trim().is_empty() {
        std::path::PathBuf::new()
    } else {
        safe_relative(root, rel)?
    };
    let dir = root.join(&rel_path);
    if !dir.is_dir() {
        bail!("{} is not a folder", display_rel(&rel_path));
    }
    let walker = ignore::WalkBuilder::new(&dir)
        .max_depth(Some(1))
        .hidden(false)
        .git_ignore(true)
        .git_exclude(true)
        .git_global(false)
        .require_git(false)
        .parents(true)
        .filter_entry(|e| e.file_name().to_str().is_none_or(|n| !HIDDEN.contains(&n)))
        .build();
    let mut entries = Vec::new();
    for item in walker.flatten() {
        if item.depth() == 0 {
            continue;
        }
        let Some(name) = item.file_name().to_str().map(String::from) else {
            continue;
        };
        let meta = item.metadata().ok();
        let is_dir = item.file_type().is_some_and(|t| t.is_dir());
        entries.push(DirEntry {
            path: display_rel(&rel_path.join(&name)),
            name,
            is_dir,
            size: if is_dir {
                0
            } else {
                meta.map(|m| m.len()).unwrap_or(0)
            },
        });
        if entries.len() >= MAX_ENTRIES {
            break;
        }
    }
    entries.sort_by(|a, b| {
        b.is_dir
            .cmp(&a.is_dir)
            .then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase()))
    });
    Ok(entries)
}

/// A file for the viewer / editor. Missing files are an error.
pub fn read_file(root: &Path, rel: &str) -> Result<FileContent> {
    let rel_path = safe_relative(root, rel)?;
    let full = root.join(&rel_path);
    let meta = fs::metadata(&full).with_context(|| format!("can't open {rel}"))?;
    if meta.is_dir() {
        bail!("{rel} is a folder");
    }
    let size = meta.len();
    let path = display_rel(&rel_path);
    if size > MAX_EDIT_BYTES {
        return Ok(FileContent {
            path,
            content: None,
            binary: false,
            too_large: true,
            size,
            version: format!("size-{size}-{}", mtime_secs(&meta)),
        });
    }
    let bytes = fs::read(&full).with_context(|| format!("can't read {rel}"))?;
    let version = version_of(&bytes);
    let text = (!bytes.contains(&0))
        .then(|| String::from_utf8(bytes).ok())
        .flatten();
    Ok(FileContent {
        path,
        binary: text.is_none(),
        content: text,
        too_large: false,
        size,
        version,
    })
}

/// Saves `content` to `rel`. With `expected_version`, refuses when the file changed since
/// it was read (or was deleted); without it, refuses to overwrite an existing file.
/// Returns the new version.
pub fn write_file(
    root: &Path,
    rel: &str,
    content: &str,
    expected_version: Option<&str>,
) -> Result<String> {
    let rel_path = safe_relative(root, rel)?;
    if rel_path.as_os_str().is_empty() {
        bail!("no file name");
    }
    let full = root.join(&rel_path);
    if full.is_dir() {
        bail!("{rel} is a folder");
    }
    if content.len() as u64 > MAX_EDIT_BYTES {
        bail!("too large to save from the editor (over 1 MB)");
    }
    match (full.exists(), expected_version) {
        (true, Some(expected)) => {
            let current =
                version_of(&fs::read(&full).with_context(|| format!("can't read {rel}"))?);
            if current != expected {
                bail!(
                    "{rel} changed since you opened it (probably the agent). Reload it, then redo your edit."
                );
            }
        }
        (true, None) => bail!("{rel} already exists"),
        (false, Some(_)) => bail!("{rel} was deleted since you opened it"),
        (false, None) => {}
    }
    if let Some(parent) = full.parent() {
        fs::create_dir_all(parent).with_context(|| format!("can't create the folder for {rel}"))?;
    }
    fs::write(&full, content).with_context(|| format!("can't save {rel}"))?;
    Ok(version_of(content.as_bytes()))
}

fn version_of(bytes: &[u8]) -> String {
    let mut h = DefaultHasher::new();
    bytes.hash(&mut h);
    format!("{:x}-{}", h.finish(), bytes.len())
}

fn mtime_secs(meta: &fs::Metadata) -> u64 {
    meta.modified()
        .ok()
        .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

fn display_rel(p: &Path) -> String {
    p.components()
        .map(|c| c.as_os_str().to_string_lossy())
        .collect::<Vec<_>>()
        .join("/")
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    fn root(tag: &str) -> PathBuf {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let d = std::env::temp_dir().join(format!("omegaz-files-{tag}-{nanos}"));
        fs::create_dir_all(d.join("src/deep")).unwrap();
        fs::create_dir_all(d.join("node_modules/x")).unwrap();
        fs::write(d.join("src/main.rs"), "fn main() {}\n").unwrap();
        fs::write(d.join("src/deep/a.txt"), "a").unwrap();
        fs::write(d.join("README.md"), "# hi").unwrap();
        fs::write(d.join("build.log"), "noise").unwrap();
        fs::write(d.join(".gitignore"), "*.log\n").unwrap();
        fs::write(d.join("logo.png"), [0u8, 159, 146, 150]).unwrap();
        d
    }

    #[test]
    fn lists_one_level_folders_first_and_skips_ignored() {
        let r = root("list");
        let top = list_dir(&r, "").unwrap();
        let names: Vec<&str> = top.iter().map(|e| e.name.as_str()).collect();
        assert_eq!(names[0], "src", "folders first");
        assert!(names.contains(&"README.md") && names.contains(&".gitignore"));
        assert!(!names.contains(&"node_modules"), "heavy folders hidden");
        assert!(!names.contains(&"build.log"), ".gitignore respected");
        let src = list_dir(&r, "src").unwrap();
        assert_eq!(src[0].path, "src/deep");
        assert_eq!(src[1].path, "src/main.rs");
        assert!(list_dir(&r, "../").is_err());
        let _ = fs::remove_dir_all(&r);
    }

    #[test]
    fn reads_text_and_flags_binary() {
        let r = root("read");
        let f = read_file(&r, "src/main.rs").unwrap();
        assert_eq!(f.content.as_deref(), Some("fn main() {}\n"));
        assert!(!f.binary);
        let png = read_file(&r, "logo.png").unwrap();
        assert!(png.binary && png.content.is_none());
        assert!(read_file(&r, "/etc/hosts").is_err());
        assert!(read_file(&r, "src").is_err());
        let _ = fs::remove_dir_all(&r);
    }

    #[test]
    fn writes_check_the_version_so_agent_changes_are_not_overwritten() {
        let r = root("write");
        let opened = read_file(&r, "src/main.rs").unwrap();
        let v2 = write_file(
            &r,
            "src/main.rs",
            "fn main() { 1 }\n",
            Some(&opened.version),
        )
        .unwrap();
        assert_ne!(v2, opened.version);

        // the agent changes the file; a save based on the old version is refused
        fs::write(r.join("src/main.rs"), "agent edit").unwrap();
        let err = write_file(&r, "src/main.rs", "mine", Some(&v2)).unwrap_err();
        assert!(format!("{err:#}").contains("changed since you opened it"));
        assert_eq!(
            fs::read_to_string(r.join("src/main.rs")).unwrap(),
            "agent edit"
        );

        // new files need no version, but can't clobber an existing one that way
        write_file(&r, "src/new/b.rs", "new", None).unwrap();
        assert!(write_file(&r, "src/new/b.rs", "again", None).is_err());
        assert!(write_file(&r, "../outside.txt", "x", None).is_err());
        let _ = fs::remove_dir_all(&r);
    }
}
