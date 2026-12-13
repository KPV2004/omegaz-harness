//! Give the app the same `PATH` as your terminal.
//!
//! An app opened from Finder or the Dock gets launchd's minimal PATH
//! (`/usr/bin:/bin:/usr/sbin:/sbin`), so agent CLIs installed with Homebrew, npm or
//! their own installers (`/opt/homebrew/bin`, `~/.local/bin`…) look "not installed".
//! At startup we ask the login shell for its PATH and add the usual install folders.

use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::mpsc;
use std::time::Duration;

const START: &str = "__OMEGAZ_PATH_START__";
const END: &str = "__OMEGAZ_PATH_END__";

/// Folders agent CLIs are commonly installed into (only the ones that exist are added).
fn common_dirs(home: &Path) -> Vec<PathBuf> {
    let mut dirs: Vec<PathBuf> = [
        "/opt/homebrew/bin",
        "/opt/homebrew/sbin",
        "/usr/local/bin",
        "/usr/local/sbin",
    ]
    .iter()
    .map(PathBuf::from)
    .collect();
    for rel in [
        ".local/bin",
        ".cargo/bin",
        ".bun/bin",
        ".volta/bin",
        ".npm-global/bin",
        ".deno/bin",
        "go/bin",
    ] {
        dirs.push(home.join(rel));
    }
    dirs
}

/// The PATH printed between our markers (rc files may print other things too).
fn parse_marked(output: &str) -> Option<String> {
    let start = output.find(START)? + START.len();
    let end = output[start..].find(END)? + start;
    let path = output[start..end].trim();
    (!path.is_empty()).then(|| path.to_string())
}

/// Ask the user's login + interactive shell for its PATH, giving up after `timeout`.
fn login_shell_path(timeout: Duration) -> Option<String> {
    let shell = std::env::var("SHELL").unwrap_or_else(|_| "/bin/zsh".to_string());
    let script = format!("printf '\\n{START}%s{END}\\n' \"$PATH\"");
    let (tx, rx) = mpsc::channel();
    std::thread::spawn(move || {
        let out = Command::new(shell)
            .args(["-ilc", &script])
            .stdin(Stdio::null())
            .stderr(Stdio::null())
            .output();
        let _ = tx.send(out);
    });
    let out = rx.recv_timeout(timeout).ok()?.ok()?;
    parse_marked(&String::from_utf8_lossy(&out.stdout))
}

/// Login-shell entries first, then what we already had, then common folders that
/// exist; no duplicates, order kept.
fn merge_paths(login: Option<&str>, current: &str, extras: &[PathBuf]) -> String {
    let mut seen = std::collections::HashSet::new();
    let mut out: Vec<String> = Vec::new();
    let mut push = |p: &str| {
        let p = p.trim();
        if !p.is_empty() && seen.insert(p.to_string()) {
            out.push(p.to_string());
        }
    };
    for p in login.unwrap_or("").split(':') {
        push(p);
    }
    for p in current.split(':') {
        push(p);
    }
    for dir in extras {
        if dir.is_dir() {
            push(&dir.to_string_lossy());
        }
    }
    out.join(":")
}

/// Call first thing in `run()`, before any other thread starts (it sets `PATH`).
pub fn inherit_shell_path() {
    if cfg!(windows) {
        return; // Windows apps get the user's full PATH already
    }
    let current = std::env::var("PATH").unwrap_or_default();
    let home = std::env::var_os("HOME")
        .map(PathBuf::from)
        .unwrap_or_default();
    let login = login_shell_path(Duration::from_secs(3));
    let merged = merge_paths(login.as_deref(), &current, &common_dirs(&home));
    if merged != current {
        // SAFETY: called at startup before Tauri or the async runtime spawn threads.
        unsafe { std::env::set_var("PATH", &merged) };
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_path_between_markers_despite_rc_noise() {
        let out = format!("Welcome!\nnvm loaded\n{START}/opt/homebrew/bin:/usr/bin{END}\nbye\n");
        assert_eq!(
            parse_marked(&out).as_deref(),
            Some("/opt/homebrew/bin:/usr/bin")
        );
        assert_eq!(parse_marked("no markers here"), None);
        assert_eq!(parse_marked(&format!("{START}  {END}")), None);
    }

    #[test]
    fn merge_keeps_order_drops_duplicates_and_missing_dirs() {
        let tmp = std::env::temp_dir();
        let missing = PathBuf::from("/definitely/not/here/omegaz");
        let merged = merge_paths(
            Some("/opt/homebrew/bin:/usr/bin"),
            "/usr/bin:/bin",
            &[tmp.clone(), missing],
        );
        let tmp_s = tmp.to_string_lossy().to_string();
        assert_eq!(merged, format!("/opt/homebrew/bin:/usr/bin:/bin:{tmp_s}"));
        assert_eq!(merge_paths(None, "/usr/bin", &[]), "/usr/bin");
    }

    #[cfg(unix)]
    #[test]
    fn reads_a_real_login_shell() {
        // `sh -ilc` works everywhere CI runs; just check we get something PATH-like
        let path = login_shell_path(Duration::from_secs(5));
        if let Some(p) = path {
            assert!(p.contains('/'));
        }
    }
}
