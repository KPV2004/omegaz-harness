//! Give the app the same `PATH` as your terminal.
//!
//! An app opened from Finder or the Dock gets launchd's minimal PATH
//! (`/usr/bin:/bin:/usr/sbin:/sbin`), so agent CLIs installed with Homebrew, npm or
//! their own installers (`/opt/homebrew/bin`, `~/.local/bin`…) look "not installed".
//! At startup we ask the login shell for its PATH and add the usual install folders.

use std::ffi::{OsStr, OsString};
use std::path::{Path, PathBuf};
#[cfg(any(not(windows), test))]
use std::process::{Command, Stdio};
#[cfg(any(not(windows), test))]
use std::sync::mpsc;
#[cfg(any(not(windows), test))]
use std::time::Duration;

#[cfg(any(not(windows), test))]
const START: &str = "__OMEGAZ_PATH_START__";
#[cfg(any(not(windows), test))]
const END: &str = "__OMEGAZ_PATH_END__";

/// Folders agent CLIs are commonly installed into (only the ones that exist are added).
#[cfg(not(windows))]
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
#[cfg(any(not(windows), test))]
fn parse_marked(output: &str) -> Option<String> {
    let start = output.find(START)? + START.len();
    let end = output[start..].find(END)? + start;
    let path = output[start..end].trim();
    (!path.is_empty()).then(|| path.to_string())
}

/// Environment variables holding API keys omegaZ reads (model APIs and web search).
/// People set these in `~/.zshrc`, which an app opened from Finder never sees.
#[cfg(not(windows))]
const KEY_VARS: &[&str] = &[
    "ANTHROPIC_API_KEY",
    "OPENAI_API_KEY",
    "GEMINI_API_KEY",
    "GOOGLE_API_KEY",
    "OLLAMA_HOST",
];

#[cfg(any(not(windows), test))]
const VAR_START: &str = "__OMEGAZ_VAR__";
#[cfg(any(not(windows), test))]
const VAR_END: &str = "__OMEGAZ_VAR_END__";

/// Only plain variable names go into the shell script.
#[cfg(any(not(windows), test))]
fn is_var_name(name: &str) -> bool {
    let mut chars = name.chars();
    matches!(chars.next(), Some(c) if c.is_ascii_uppercase() || c == '_')
        && chars.all(|c| c.is_ascii_uppercase() || c.is_ascii_digit() || c == '_')
        && name.len() <= 64
}

/// `NAME=value` pairs printed between our markers; empty values are left out.
#[cfg(any(not(windows), test))]
fn parse_vars(output: &str) -> Vec<(String, String)> {
    let mut vars = Vec::new();
    let mut rest = output;
    while let Some(start) = rest.find(VAR_START) {
        let after = &rest[start + VAR_START.len()..];
        let Some(end) = after.find(VAR_END) else {
            break;
        };
        if let Some((name, value)) = after[..end].split_once('=') {
            let value = value.trim();
            if is_var_name(name) && !value.is_empty() {
                vars.push((name.to_string(), value.to_string()));
            }
        }
        rest = &after[end + VAR_END.len()..];
    }
    vars
}

/// The key variable names to look up: the standard ones plus any `api_key_env` set in
/// config.toml (profiles, providers, research).
#[cfg(not(windows))]
fn key_var_names() -> Vec<String> {
    let mut names: Vec<String> = KEY_VARS.iter().map(|s| s.to_string()).collect();
    let cfg = omegaz_core::config::omegaz_home()
        .ok()
        .and_then(|home| omegaz_core::config::load_config(&home).ok());
    if let Some(cfg) = cfg {
        let custom = cfg
            .profiles
            .values()
            .map(|p| p.api_key_env.clone())
            .chain(cfg.providers.values().filter_map(|p| p.api_key_env.clone()));
        for name in custom {
            let name = name.trim().to_string();
            if is_var_name(&name) && !names.contains(&name) {
                names.push(name);
            }
        }
    }
    names
}

/// Ask the user's login + interactive shell for its PATH, giving up after `timeout`.
#[cfg(all(unix, test))]
fn login_shell_path(timeout: Duration) -> Option<String> {
    parse_marked(&login_shell_output(&[], timeout)?)
}

/// Runs the user's login + interactive shell once and prints PATH and the given
/// variables between markers. `None` when the shell fails or takes longer than `timeout`.
#[cfg(any(not(windows), test))]
fn login_shell_output(var_names: &[String], timeout: Duration) -> Option<String> {
    let shell = std::env::var("SHELL").unwrap_or_else(|_| "/bin/zsh".to_string());
    let mut script = format!("printf '\\n{START}%s{END}\\n' \"$PATH\"");
    for name in var_names.iter().filter(|n| is_var_name(n)) {
        script.push_str(&format!(
            "; printf '\\n{VAR_START}{name}=%s{VAR_END}\\n' \"${name}\""
        ));
    }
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
    Some(String::from_utf8_lossy(&out.stdout).into_owned())
}

fn dedup_key(path: &Path, case_insensitive: bool) -> OsString {
    if case_insensitive {
        let s = path.to_string_lossy();
        let trimmed = s.trim_end_matches(['\\', '/']);
        let norm = if trimmed.is_empty() {
            s.as_ref()
        } else {
            trimmed
        };
        OsString::from(norm.to_ascii_lowercase())
    } else {
        path.as_os_str().to_os_string()
    }
}

/// Login-shell entries first, then what we already had, then common folders that
/// exist; no duplicates, order kept, using OS-native `PATH` separators (`:` on Unix,
/// `;` on Windows).
fn merge_paths(login: Option<&OsStr>, current: &OsStr, extras: &[PathBuf]) -> OsString {
    merge_paths_inner(login, current, extras, cfg!(windows))
}

fn merge_paths_inner(
    login: Option<&OsStr>,
    current: &OsStr,
    extras: &[PathBuf],
    case_insensitive: bool,
) -> OsString {
    let mut seen = std::collections::HashSet::new();
    let mut out: Vec<PathBuf> = Vec::new();
    let mut push = |p: PathBuf| {
        if p.as_os_str().is_empty() {
            return;
        }
        let p = match p.to_str() {
            Some(s) => {
                let trimmed = s.trim();
                if trimmed.is_empty() {
                    return;
                }
                if trimmed.len() == s.len() {
                    p
                } else {
                    PathBuf::from(trimmed)
                }
            }
            None => p,
        };
        if seen.insert(dedup_key(&p, case_insensitive)) {
            out.push(p);
        }
    };
    if let Some(login) = login {
        for p in std::env::split_paths(login) {
            push(p);
        }
    }
    for p in std::env::split_paths(current) {
        push(p);
    }
    for dir in extras {
        if dir.is_dir() {
            push(dir.clone());
        }
    }
    std::env::join_paths(&out).unwrap_or_else(|_| current.to_os_string())
}

/// Call first thing in `run()`, before any other thread starts (it sets `PATH` and the
/// API key variables a Finder-launched app would otherwise miss, and on Windows augments
/// `PATH` with common user CLI install folders).
pub fn inherit_shell_path() {
    #[cfg(windows)]
    {
        let current = std::env::var_os("PATH").unwrap_or_default();
        let extras = omegaz_core::platform::fallback_bin_dirs();
        let merged = merge_paths(None, &current, &extras);
        // SAFETY: called at startup before Tauri or the async runtime spawn threads.
        if merged != current {
            unsafe { std::env::set_var("PATH", &merged) };
        }
    }

    #[cfg(not(windows))]
    {
        let current = std::env::var_os("PATH").unwrap_or_default();
        let home = std::env::var_os("HOME")
            .map(PathBuf::from)
            .unwrap_or_default();
        // only ask for keys this process doesn't have (started from a terminal: it has them)
        let missing: Vec<String> = key_var_names()
            .into_iter()
            .filter(|n| std::env::var_os(n).is_none())
            .collect();
        let output = login_shell_output(&missing, Duration::from_secs(3));
        let login = output.as_deref().and_then(parse_marked);
        let merged = merge_paths(
            login.as_deref().map(OsStr::new),
            &current,
            &common_dirs(&home),
        );
        // SAFETY: called at startup before Tauri or the async runtime spawn threads.
        if merged != current {
            unsafe { std::env::set_var("PATH", &merged) };
        }
        for (name, value) in output.as_deref().map(parse_vars).unwrap_or_default() {
            if missing.contains(&name) {
                unsafe { std::env::set_var(&name, value) };
            }
        }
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
        let login = std::env::join_paths(["/opt/homebrew/bin", "/usr/bin"]).unwrap();
        let current = std::env::join_paths(["/usr/bin", "/bin"]).unwrap();
        let merged = merge_paths(Some(&login), &current, &[tmp.clone(), missing]);
        let expected = std::env::join_paths([
            Path::new("/opt/homebrew/bin"),
            Path::new("/usr/bin"),
            Path::new("/bin"),
            tmp.as_path(),
        ])
        .unwrap();
        assert_eq!(merged, expected);
        assert_eq!(
            merge_paths(None, OsStr::new("/usr/bin"), &[]),
            OsString::from("/usr/bin")
        );
    }

    #[test]
    fn merge_case_insensitive_deduplicates_windows_style_paths() {
        let current = std::env::join_paths(["/Users/Dev/Bin", "/usr/bin"]).unwrap();
        let login = std::env::join_paths(["/users/dev/bin/", "/opt/bin"]).unwrap();
        let merged = merge_paths_inner(Some(&login), &current, &[], true);
        let entries: Vec<PathBuf> = std::env::split_paths(&merged).collect();
        assert_eq!(
            entries,
            vec![
                PathBuf::from("/users/dev/bin/"),
                PathBuf::from("/opt/bin"),
                PathBuf::from("/usr/bin"),
            ]
        );
    }

    #[test]
    fn parses_variables_and_rejects_bad_names() {
        let out = format!(
            "noise\n{VAR_START}GEMINI_API_KEY=gm-123{VAR_END}\n{VAR_START}OPENAI_API_KEY={VAR_END}\n{VAR_START}bad-name=x{VAR_END}\n"
        );
        assert_eq!(
            parse_vars(&out),
            vec![("GEMINI_API_KEY".to_string(), "gm-123".to_string())]
        );
        assert!(is_var_name("MY_KEY_2"));
        for bad in ["", "lower", "A B", "A;rm -rf", "$(x)", "2START"] {
            assert!(!is_var_name(bad), "{bad}");
        }
    }

    #[cfg(unix)]
    #[test]
    fn reads_variables_from_a_real_shell() {
        // HOME is always set; read it the same way as a key
        let out = login_shell_output(&["HOME".to_string()], Duration::from_secs(5));
        if let Some(out) = out {
            let vars = parse_vars(&out);
            assert!(vars.iter().any(|(n, v)| n == "HOME" && v.starts_with('/')));
        }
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
