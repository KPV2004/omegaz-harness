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

/// Environment variables holding API keys omegaZ reads (model APIs and web search).
/// People set these in `~/.zshrc`, which an app opened from Finder never sees.
const KEY_VARS: &[&str] = &[
    "ANTHROPIC_API_KEY",
    "OPENAI_API_KEY",
    "GEMINI_API_KEY",
    "GOOGLE_API_KEY",
    "OLLAMA_HOST",
    "TAVILY_API_KEY",
    "BRAVE_SEARCH_API_KEY",
    "EXA_API_KEY",
];

const VAR_START: &str = "__OMEGAZ_VAR__";
const VAR_END: &str = "__OMEGAZ_VAR_END__";

/// Only plain variable names go into the shell script.
fn is_var_name(name: &str) -> bool {
    let mut chars = name.chars();
    matches!(chars.next(), Some(c) if c.is_ascii_uppercase() || c == '_')
        && chars.all(|c| c.is_ascii_uppercase() || c.is_ascii_digit() || c == '_')
        && name.len() <= 64
}

/// `NAME=value` pairs printed between our markers; empty values are left out.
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
            .chain(cfg.providers.values().filter_map(|p| p.api_key_env.clone()))
            .chain(cfg.research.api_key_env.clone());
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
#[cfg(test)]
fn login_shell_path(timeout: Duration) -> Option<String> {
    parse_marked(&login_shell_output(&[], timeout)?)
}

/// Runs the user's login + interactive shell once and prints PATH and the given
/// variables between markers. `None` when the shell fails or takes longer than `timeout`.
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

/// Call first thing in `run()`, before any other thread starts (it sets `PATH` and the
/// API key variables a Finder-launched app would otherwise miss).
pub fn inherit_shell_path() {
    if cfg!(windows) {
        return; // Windows apps get the user's full environment already
    }
    let current = std::env::var("PATH").unwrap_or_default();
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
    let merged = merge_paths(login.as_deref(), &current, &common_dirs(&home));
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

    #[test]
    fn parses_variables_and_rejects_bad_names() {
        let out = format!(
            "noise\n{VAR_START}TAVILY_API_KEY=tv-123{VAR_END}\n{VAR_START}EXA_API_KEY={VAR_END}\n{VAR_START}bad-name=x{VAR_END}\n"
        );
        assert_eq!(
            parse_vars(&out),
            vec![("TAVILY_API_KEY".to_string(), "tv-123".to_string())]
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
