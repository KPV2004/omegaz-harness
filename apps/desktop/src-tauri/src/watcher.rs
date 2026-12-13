use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::time::{Duration, UNIX_EPOCH};

use tauri::Emitter;

const POLL_INTERVAL: Duration = Duration::from_millis(600);

/// Starts a background polling thread that watches `~/.omegaz/themes` and
/// `~/.omegaz/mods` and emits Tauri events when their contents change.
pub fn start(app: tauri::AppHandle) {
    let home = match omegaz_core::config::omegaz_home() {
        Ok(path) => path,
        Err(err) => {
            tracing::warn!("Failed to resolve omegaz home for file watcher: {err}");
            return;
        }
    };

    let themes_dir = home.join("themes");
    let mods_dir = home.join("mods");

    if let Err(err) = std::thread::Builder::new()
        .name("omegaz-watcher".into())
        .spawn(move || {
            let mut themes_snapshot = snapshot_dir(&themes_dir);
            let mut mods_snapshot = snapshot_dir(&mods_dir);

            loop {
                std::thread::sleep(POLL_INTERVAL);

                let next_themes = snapshot_dir(&themes_dir);
                if next_themes != themes_snapshot {
                    themes_snapshot = next_themes;
                    if let Err(err) = app.emit("omegaz://themes-changed", ()) {
                        tracing::warn!("Failed to emit omegaz://themes-changed: {err}");
                    }
                }

                let next_mods = snapshot_dir(&mods_dir);
                if next_mods != mods_snapshot {
                    mods_snapshot = next_mods;
                    if let Err(err) = app.emit("omegaz://mods-changed", ()) {
                        tracing::warn!("Failed to emit omegaz://mods-changed: {err}");
                    }
                }
            }
        })
    {
        tracing::warn!("Failed to spawn omegaz-watcher thread: {err}");
    }
}

/// Returns a deterministic snapshot of regular files under `root`, keyed by
/// relative path with `(byte_len, modified_nanos_since_epoch)` values.
/// Returns an empty map if `root` does not exist or is not a directory.
pub(crate) fn snapshot_dir(root: &Path) -> BTreeMap<PathBuf, (u64, u128)> {
    let mut snapshot = BTreeMap::new();
    if !root.is_dir() {
        return snapshot;
    }
    collect_dir(root, root, &mut snapshot);
    snapshot
}

fn collect_dir(root: &Path, dir: &Path, out: &mut BTreeMap<PathBuf, (u64, u128)>) {
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };

    for entry in entries.flatten() {
        let file_name = entry.file_name();
        let name = file_name.to_string_lossy();
        if should_skip(&name) {
            continue;
        }

        let path = entry.path();
        let Ok(file_type) = entry.file_type() else {
            continue;
        };

        if file_type.is_dir() {
            collect_dir(root, &path, out);
        } else if file_type.is_file() {
            let Ok(metadata) = entry.metadata() else {
                continue;
            };
            let Ok(rel_path) = path.strip_prefix(root) else {
                continue;
            };
            let modified_nanos = metadata
                .modified()
                .ok()
                .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
                .map(|d| d.as_nanos())
                .unwrap_or(0);
            out.insert(rel_path.to_path_buf(), (metadata.len(), modified_nanos));
        }
    }
}

fn should_skip(name: &str) -> bool {
    name == ".git"
        || name == "node_modules"
        || name == ".DS_Store"
        || name.ends_with(".swp")
        || name.ends_with(".tmp")
        || name.ends_with('~')
        || (name.starts_with('#') && name.ends_with('#') && name.len() >= 2)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicU64, Ordering};
    use std::time::SystemTime;

    static NEXT_ID: AtomicU64 = AtomicU64::new(0);

    struct TestTempDir {
        path: PathBuf,
    }

    impl TestTempDir {
        fn new(prefix: &str) -> Self {
            let id = NEXT_ID.fetch_add(1, Ordering::Relaxed);
            let nanos = SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .map(|d| d.as_nanos())
                .unwrap_or(0);
            let path = std::env::temp_dir().join(format!(
                "omegaz-watcher-{prefix}-{}-{id}-{nanos}",
                std::process::id()
            ));
            fs::create_dir_all(&path).expect("create test temp dir");
            Self { path }
        }
    }

    impl Drop for TestTempDir {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.path);
        }
    }

    #[test]
    fn missing_dir_returns_empty_snapshot() {
        let tmp = TestTempDir::new("missing");
        let missing = tmp.path.join("does-not-exist");
        assert!(snapshot_dir(&missing).is_empty());
    }

    #[test]
    fn add_edit_and_delete_change_snapshot() {
        let tmp = TestTempDir::new("crud");
        let initial = snapshot_dir(&tmp.path);
        assert!(initial.is_empty());

        let file_a = tmp.path.join("a.toml");
        fs::write(&file_a, "name = 'one'\n").expect("write a.toml");
        let after_add = snapshot_dir(&tmp.path);
        assert_ne!(after_add, initial);
        assert!(after_add.contains_key(Path::new("a.toml")));

        let nested_dir = tmp.path.join("nested");
        fs::create_dir_all(&nested_dir).expect("create nested dir");
        let file_b = nested_dir.join("b.json");
        fs::write(&file_b, "{}").expect("write b.json");

        fs::write(&file_a, "name = 'one-updated-longer'\n").expect("edit a.toml");
        let after_edit = snapshot_dir(&tmp.path);
        assert_ne!(after_edit, after_add);
        assert!(after_edit.contains_key(&PathBuf::from("nested").join("b.json")));

        fs::remove_file(&file_a).expect("delete a.toml");
        let after_delete = snapshot_dir(&tmp.path);
        assert_ne!(after_delete, after_edit);
        assert!(!after_delete.contains_key(Path::new("a.toml")));
        assert!(after_delete.contains_key(&PathBuf::from("nested").join("b.json")));
    }

    #[test]
    fn ignores_ds_store_git_and_temp_files() {
        let tmp = TestTempDir::new("ignore");
        fs::write(tmp.path.join(".DS_Store"), "junk").expect("write .DS_Store");
        fs::create_dir_all(tmp.path.join(".git")).expect("create .git");
        fs::write(tmp.path.join(".git/HEAD"), "ref: refs/heads/main").expect("write .git/HEAD");
        fs::create_dir_all(tmp.path.join("node_modules/pkg")).expect("create node_modules");
        fs::write(
            tmp.path.join("node_modules/pkg/index.js"),
            "module.exports = {};",
        )
        .expect("write node_modules file");
        fs::write(tmp.path.join("theme.toml.swp"), "swap").expect("write swp");
        fs::write(tmp.path.join("theme.tmp"), "tmp").expect("write tmp");
        fs::write(tmp.path.join("theme.toml~"), "backup").expect("write tilde");
        fs::write(tmp.path.join("#theme.toml#"), "autosave").expect("write #...#");
        fs::write(tmp.path.join("theme.toml"), "id = 'real'\n").expect("write theme.toml");

        let snap = snapshot_dir(&tmp.path);
        assert_eq!(snap.len(), 1);
        assert!(snap.contains_key(Path::new("theme.toml")));
    }
}
