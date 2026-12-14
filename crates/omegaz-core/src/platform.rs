//! Cross-platform process, binary discovery, and path helpers.
//!
//! Centralizes Windows/macOS/Linux differences:
//! - stripping Windows `\\?\` verbatim prefixes returned by `std::fs::canonicalize`
//! - hiding console windows (`CREATE_NO_WINDOW`) when spawning subprocesses on Windows
//! - finding binaries across `PATH` + OS-specific fallback install directories,
//!   respecting `PATHEXT` and skipping extensionless POSIX `#!` shims on Windows
//! - unwrapping npm `.cmd` shims to `node <script.js>` so multiline prompts work on
//!   Windows without hitting Rust's CVE-2024-24576 `.cmd` newline rejection

use std::borrow::Cow;
#[cfg(windows)]
use std::ffi::OsStr;
use std::io;
use std::path::{Path, PathBuf};

#[cfg(windows)]
const CREATE_NO_WINDOW: u32 = 0x0800_0000;

/// Strip Windows `\\?\` / `\\?\UNC\` verbatim path prefixes so paths can be passed to
/// `cmd.exe`, `git`, Node CLIs, and `Path::strip_prefix` reliably.
///
/// Works on any OS (useful for cross-platform string handling and unit tests).
pub fn strip_verbatim(path: PathBuf) -> PathBuf {
    match path.to_str() {
        Some(s) => match strip_verbatim_str(s) {
            Cow::Borrowed(stripped) if stripped.len() == s.len() => path,
            Cow::Borrowed(stripped) => PathBuf::from(stripped),
            Cow::Owned(owned) => PathBuf::from(owned),
        },
        None => path,
    }
}

fn strip_verbatim_str(s: &str) -> Cow<'_, str> {
    if let Some(rest) = s
        .strip_prefix(r"\\?\UNC\")
        .or_else(|| s.strip_prefix(r"\\?\unc\"))
    {
        Cow::Owned(format!(r"\\{rest}"))
    } else if let Some(rest) = s.strip_prefix(r"\\?\") {
        Cow::Borrowed(rest)
    } else {
        Cow::Borrowed(s)
    }
}

/// `std::fs::canonicalize` with Windows `\\?\` verbatim prefixes removed.
pub fn canonicalize_clean(path: &Path) -> io::Result<PathBuf> {
    std::fs::canonicalize(path).map(strip_verbatim)
}

/// Prevent a flashing console window when spawning a `std::process::Command` from a GUI
/// app on Windows. No-op on Unix.
pub fn hide_window_std(cmd: &mut std::process::Command) {
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(CREATE_NO_WINDOW);
    }
    #[cfg(not(windows))]
    {
        let _ = cmd;
    }
}

/// Prevent a flashing console window when spawning a `tokio::process::Command` from a GUI
/// app on Windows. No-op on Unix.
pub fn hide_window_tokio(cmd: &mut tokio::process::Command) {
    #[cfg(windows)]
    {
        cmd.creation_flags(CREATE_NO_WINDOW);
    }
    #[cfg(not(windows))]
    {
        let _ = cmd;
    }
}

/// Common binary install directories checked after `PATH` (for GUI-launched apps whose
/// inherited `PATH` is minimal).
pub fn fallback_bin_dirs() -> Vec<PathBuf> {
    let mut dirs = Vec::new();

    #[cfg(windows)]
    {
        if let Some(appdata) = non_empty_env("APPDATA") {
            dirs.push(appdata.join("npm"));
        }
        if let Some(local) = non_empty_env("LOCALAPPDATA") {
            dirs.push(local.join("Programs").join("Ollama"));
            dirs.push(
                local
                    .join("Programs")
                    .join("Antigravity")
                    .join("resources")
                    .join("app")
                    .join("bin"),
            );
            dirs.push(local.join("pnpm"));
        }
        if let Some(home) = non_empty_env("USERPROFILE")
            .or_else(|| directories::BaseDirs::new().map(|b| b.home_dir().to_path_buf()))
        {
            dirs.push(home.join(".local").join("bin"));
            dirs.push(home.join(".claude").join("local"));
            dirs.push(home.join(".bun").join("bin"));
            dirs.push(home.join(".cargo").join("bin"));
            dirs.push(home.join("scoop").join("shims"));
            dirs.push(home.join(".volta").join("bin"));
            dirs.push(home.join(".deno").join("bin"));
        }
        if let Some(pf) = non_empty_env("ProgramFiles") {
            dirs.push(pf.join("nodejs"));
        }
    }

    #[cfg(not(windows))]
    {
        if let Some(home) = non_empty_env("HOME")
            .or_else(|| directories::BaseDirs::new().map(|b| b.home_dir().to_path_buf()))
        {
            dirs.push(home.join(".local/bin"));
            dirs.push(home.join(".claude/local"));
            dirs.push(home.join(".npm-global/bin"));
            dirs.push(home.join(".bun/bin"));
            dirs.push(home.join(".cargo/bin"));
            dirs.push(home.join(".volta/bin"));
            dirs.push(home.join(".deno/bin"));
        }
        dirs.push(PathBuf::from("/opt/homebrew/bin"));
        dirs.push(PathBuf::from("/usr/local/bin"));
    }

    dirs
}

fn non_empty_env(key: &str) -> Option<PathBuf> {
    let val = std::env::var_os(key)?;
    if val.is_empty() {
        None
    } else {
        Some(PathBuf::from(val))
    }
}

/// Ordered lowercase extensions (with leading `.`) for Windows binary lookup,
/// prioritizing `.exe` > `.cmd` > `.bat` > `.com`, followed by any remaining `PATHEXT` entries.
#[cfg(any(windows, test))]
fn windows_pathext_order(pathext_env: Option<&str>) -> Vec<String> {
    const PREFERRED: &[&str] = &[".exe", ".cmd", ".bat", ".com"];

    let parsed: Vec<String> = pathext_env
        .unwrap_or_default()
        .split(';')
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(|s| {
            let lower = s.to_ascii_lowercase();
            if lower.starts_with('.') {
                lower
            } else {
                format!(".{lower}")
            }
        })
        .collect();

    if parsed.is_empty() {
        return PREFERRED.iter().map(|s| (*s).to_string()).collect();
    }

    let mut ordered = Vec::with_capacity(parsed.len());
    for pref in PREFERRED {
        if parsed.iter().any(|e| e == pref) {
            ordered.push((*pref).to_string());
        }
    }
    for ext in parsed {
        if !ordered.iter().any(|e| e == &ext) {
            ordered.push(ext);
        }
    }
    ordered
}

#[cfg(any(windows, test))]
fn is_posix_shebang_script(path: &Path) -> bool {
    use std::io::Read;
    let Ok(mut f) = std::fs::File::open(path) else {
        return false;
    };
    let mut header = [0u8; 2];
    f.read_exact(&mut header).is_ok() && header == *b"#!"
}

#[cfg(any(windows, test))]
fn find_windows_binary_in_dir(dir: &Path, name: &str, exts: &[String]) -> Option<PathBuf> {
    let name_path = Path::new(name);
    if name_path.extension().is_some() {
        let direct = dir.join(name);
        if direct.is_file() && !is_posix_shebang_script(&direct) {
            return Some(direct);
        }
    }

    for ext in exts {
        let candidate = dir.join(format!("{name}{ext}"));
        if candidate.is_file() && !is_posix_shebang_script(&candidate) {
            return Some(candidate);
        }
    }

    None
}

#[cfg(unix)]
fn is_unix_executable(path: &Path) -> bool {
    use std::os::unix::fs::PermissionsExt;
    let Ok(meta) = std::fs::metadata(path) else {
        return false;
    };
    meta.is_file() && (meta.permissions().mode() & 0o111 != 0)
}

/// Find an executable binary by name (or explicit path), searching `PATH` followed by
/// [`fallback_bin_dirs`].
///
/// - On Windows: resolves using `PATHEXT` (prioritizing `.exe` > `.cmd` > `.bat` > `.com`)
///   and skips extensionless POSIX `#!` scripts.
/// - On Unix: requires a regular file with an executable permission bit (`mode & 0o111 != 0`).
pub fn find_binary(name: &str) -> Option<PathBuf> {
    let name = name.trim();
    if name.is_empty() {
        return None;
    }

    let has_sep = name.contains('/') || name.contains('\\');
    if has_sep {
        let p = Path::new(name);
        #[cfg(windows)]
        {
            let pathext = std::env::var("PATHEXT").ok();
            let exts = windows_pathext_order(pathext.as_deref());
            if let (Some(parent), Some(file_name)) = (p.parent(), p.file_name()) {
                let dir = if parent.as_os_str().is_empty() {
                    Path::new(".")
                } else {
                    parent
                };
                if let Some(found) =
                    find_windows_binary_in_dir(dir, &file_name.to_string_lossy(), &exts)
                {
                    return Some(found);
                }
            }
            if p.is_file() && p.extension().is_some() && !is_posix_shebang_script(p) {
                return Some(p.to_path_buf());
            }
            return None;
        }
        #[cfg(unix)]
        {
            return is_unix_executable(p).then(|| p.to_path_buf());
        }
    }

    let mut search_dirs: Vec<PathBuf> = std::env::var_os("PATH")
        .map(|p| std::env::split_paths(&p).collect())
        .unwrap_or_default();
    for dir in fallback_bin_dirs() {
        if !search_dirs.iter().any(|d| d == &dir) {
            search_dirs.push(dir);
        }
    }

    #[cfg(windows)]
    {
        let pathext = std::env::var("PATHEXT").ok();
        let exts = windows_pathext_order(pathext.as_deref());
        for dir in search_dirs {
            if let Some(found) = find_windows_binary_in_dir(&dir, name, &exts) {
                return Some(found);
            }
        }
        None
    }

    #[cfg(unix)]
    {
        for dir in search_dirs {
            let candidate = dir.join(name);
            if is_unix_executable(&candidate) {
                return Some(candidate);
            }
        }
        None
    }
}

/// Parse a standard npm/pnpm/yarn `.cmd` shim and return `(node_binary, script_js_path)`.
///
/// Spawning `node <script.js>` directly avoids `cmd.exe` and Rust's CVE-2024-24576
/// restriction that rejects `.cmd`/`.bat` arguments containing `\r` or `\n`.
pub fn unwrap_npm_cmd_shim(cmd_path: &Path) -> Option<(PathBuf, PathBuf)> {
    let meta = std::fs::metadata(cmd_path).ok()?;
    if !meta.is_file() || meta.len() > 64 * 1024 {
        return None;
    }
    let content = std::fs::read_to_string(cmd_path).ok()?;
    let lower = content.to_ascii_lowercase();
    if !lower.contains("node") && !lower.contains("%_prog%") {
        return None;
    }

    let cmd_dir = cmd_path.parent()?;
    let script = extract_dp0_js_target(&content, cmd_dir)?;
    if !script.is_file() {
        return None;
    }

    let bundled_node_exe = cmd_dir.join("node.exe");
    let node = if bundled_node_exe.is_file() {
        bundled_node_exe
    } else if let Some(found) = find_binary("node") {
        found
    } else {
        PathBuf::from("node")
    };

    Some((node, script))
}

fn extract_dp0_js_target(content: &str, cmd_dir: &Path) -> Option<PathBuf> {
    // Look for quoted or unquoted tokens containing `%dp0%` or `%~dp0` that end with a JS extension.
    for line in content.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty()
            || trimmed.starts_with("REM ")
            || trimmed.starts_with("rem ")
            || trimmed.starts_with("::")
        {
            continue;
        }

        // First scan double-quoted segments (the standard npm cmd-shim format).
        let mut rest = trimmed;
        while let Some(open) = rest.find('"') {
            let after_open = &rest[open + 1..];
            let Some(close) = after_open.find('"') else {
                break;
            };
            let token = &after_open[..close];
            if let Some(resolved) = resolve_dp0_js_token(token, cmd_dir) {
                return Some(resolved);
            }
            rest = &after_open[close + 1..];
        }

        // Fallback: unquoted whitespace-separated tokens.
        for token in trimmed.split_whitespace() {
            let token = token.trim_matches('"');
            if let Some(resolved) = resolve_dp0_js_token(token, cmd_dir) {
                return Some(resolved);
            }
        }
    }
    None
}

fn resolve_dp0_js_token(token: &str, cmd_dir: &Path) -> Option<PathBuf> {
    let lower = token.to_ascii_lowercase();
    if !(lower.ends_with(".js") || lower.ends_with(".cjs") || lower.ends_with(".mjs")) {
        return None;
    }

    let rel = strip_dp0_prefix(token)?;
    let mut path = cmd_dir.to_path_buf();
    for segment in rel.split(['\\', '/']) {
        if !segment.is_empty() && segment != "." {
            path.push(segment);
        }
    }
    Some(path)
}

fn strip_dp0_prefix(token: &str) -> Option<&str> {
    let lower = token.to_ascii_lowercase();
    let prefix_len = if lower.starts_with("%dp0%") {
        5
    } else if lower.starts_with("%~dp0") {
        5
    } else {
        return None;
    };
    Some(token[prefix_len..].trim_start_matches(['\\', '/']))
}

#[cfg(windows)]
fn is_cmd_or_bat(path: &Path) -> bool {
    path.extension()
        .and_then(OsStr::to_str)
        .is_some_and(|ext| ext.eq_ignore_ascii_case("cmd") || ext.eq_ignore_ascii_case("bat"))
}

/// Build a `std::process::Command` for `program`:
/// - resolves `program` via [`find_binary`] (searching `PATH` + [`fallback_bin_dirs`])
/// - on Windows: unwraps npm `.cmd` shims to `node <script.js>`, wraps other `.cmd`/`.bat`
///   files in `cmd.exe /D /S /C`, and applies `CREATE_NO_WINDOW`
pub fn std_command(program: &str) -> std::process::Command {
    let resolved = find_binary(program);

    #[cfg(windows)]
    {
        let mut cmd = match resolved {
            Some(path) if is_cmd_or_bat(&path) => {
                if let Some((node, script)) = unwrap_npm_cmd_shim(&path) {
                    let mut c = std::process::Command::new(node);
                    c.arg(script);
                    c
                } else {
                    let mut c = std::process::Command::new("cmd.exe");
                    c.args(["/D", "/S", "/C"]).arg(path);
                    c
                }
            }
            Some(path) => std::process::Command::new(path),
            None => std::process::Command::new(program),
        };
        hide_window_std(&mut cmd);
        cmd
    }

    #[cfg(not(windows))]
    {
        match resolved {
            Some(path) => std::process::Command::new(path),
            None => std::process::Command::new(program),
        }
    }
}

/// Async counterpart of [`std_command`] returning a `tokio::process::Command`.
pub fn tokio_command(program: &str) -> tokio::process::Command {
    tokio::process::Command::from(std_command(program))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use std::sync::atomic::{AtomicUsize, Ordering};

    fn temp_dir(tag: &str) -> PathBuf {
        static SEQ: AtomicUsize = AtomicUsize::new(0);
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let seq = SEQ.fetch_add(1, Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!(
            "omegaz-platform-{tag}-{}-{nanos}-{seq}",
            std::process::id()
        ));
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn strip_verbatim_removes_windows_prefixes() {
        assert_eq!(
            strip_verbatim(PathBuf::from(r"\\?\C:\Users\dev\project")),
            PathBuf::from(r"C:\Users\dev\project")
        );
        assert_eq!(
            strip_verbatim(PathBuf::from(r"\\?\UNC\server\share\repo")),
            PathBuf::from(r"\\server\share\repo")
        );
        assert_eq!(
            strip_verbatim(PathBuf::from(r"\\?\unc\server\share\repo")),
            PathBuf::from(r"\\server\share\repo")
        );
        assert_eq!(
            strip_verbatim(PathBuf::from("/Users/dev/project")),
            PathBuf::from("/Users/dev/project")
        );
        assert_eq!(
            strip_verbatim(PathBuf::from(r"D:\my-project")),
            PathBuf::from(r"D:\my-project")
        );
    }

    #[test]
    fn canonicalize_clean_resolves_real_dir() {
        let dir = temp_dir("canon");
        let clean = canonicalize_clean(&dir).unwrap();
        assert!(clean.is_dir());
        assert!(!clean.to_string_lossy().starts_with(r"\\?\"));
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn windows_pathext_prioritizes_exe_cmd_bat_com() {
        assert_eq!(
            windows_pathext_order(None),
            vec![".exe", ".cmd", ".bat", ".com"]
        );
        assert_eq!(
            windows_pathext_order(Some(".COM;.EXE;.BAT;.CMD;.VBS")),
            vec![".exe", ".cmd", ".bat", ".com", ".vbs"]
        );
        assert_eq!(windows_pathext_order(Some("exe;cmd")), vec![".exe", ".cmd"]);
    }

    #[test]
    fn find_windows_binary_skips_extensionless_posix_shim_and_prefers_exe() {
        let dir = temp_dir("win-bin");
        // npm writes an extensionless POSIX script alongside `.cmd`
        fs::write(dir.join("claude"), "#!/bin/sh\nexec node cli.js \"$@\"\n").unwrap();
        fs::write(dir.join("claude.cmd"), "@ECHO off\r\n").unwrap();

        let exts = windows_pathext_order(None);
        let found = find_windows_binary_in_dir(&dir, "claude", &exts).unwrap();
        assert_eq!(found, dir.join("claude.cmd"));

        // If `.exe` also exists, `.exe` wins over `.cmd`
        fs::write(dir.join("claude.exe"), b"MZ").unwrap();
        let found_exe = find_windows_binary_in_dir(&dir, "claude", &exts).unwrap();
        assert_eq!(found_exe, dir.join("claude.exe"));

        // Only a POSIX extensionless script present -> None
        fs::write(dir.join("only-posix"), "#!/bin/sh\necho hi\n").unwrap();
        assert!(find_windows_binary_in_dir(&dir, "only-posix", &exts).is_none());

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn unwrap_npm_cmd_shim_parses_standard_and_legacy_shims() {
        let dir = temp_dir("npm-shim");
        let script = dir
            .join("node_modules")
            .join("@anthropic-ai")
            .join("claude-code")
            .join("cli.js");
        fs::create_dir_all(script.parent().unwrap()).unwrap();
        fs::write(&script, "console.log('hi');\n").unwrap();

        // Standard modern npm cmd-shim with bundled node.exe
        let bundled_node = dir.join("node.exe");
        fs::write(&bundled_node, b"MZ").unwrap();
        let modern_cmd = dir.join("claude.cmd");
        fs::write(
            &modern_cmd,
            "@ECHO off\r\n\
             GOTO start\r\n\
             :find_dp0\r\n\
             SET dp0=%~dp0\r\n\
             EXIT /b\r\n\
             :start\r\n\
             SETLOCAL\r\n\
             CALL :find_dp0\r\n\
             IF EXIST \"%dp0%\\node.exe\" (\r\n\
               SET \"_prog=%dp0%\\node.exe\"\r\n\
             ) ELSE (\r\n\
               SET \"_prog=node\"\r\n\
             )\r\n\
             endLocal & goto #_undefined_# 2>NUL || title %COMSPEC% & \"%_prog%\"  \"%dp0%\\node_modules\\@anthropic-ai\\claude-code\\cli.js\" %*\r\n",
        )
        .unwrap();

        let (node, target) = unwrap_npm_cmd_shim(&modern_cmd).expect("should unwrap modern shim");
        assert_eq!(node, bundled_node);
        assert_eq!(target, script);

        // Legacy `node "%~dp0\node_modules\..."` shim without bundled node.exe
        fs::remove_file(&bundled_node).unwrap();
        let legacy_cmd = dir.join("legacy.cmd");
        fs::write(
            &legacy_cmd,
            "@ECHO off\r\nnode  \"%~dp0\\node_modules\\@anthropic-ai\\claude-code\\cli.js\" %*\r\n",
        )
        .unwrap();
        let (_, legacy_target) =
            unwrap_npm_cmd_shim(&legacy_cmd).expect("should unwrap legacy shim");
        assert_eq!(legacy_target, script);

        // Non-node .cmd returns None
        let plain_cmd = dir.join("plain.cmd");
        fs::write(&plain_cmd, "@ECHO off\r\necho hello\r\n").unwrap();
        assert!(unwrap_npm_cmd_shim(&plain_cmd).is_none());

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn find_binary_returns_none_for_missing_and_empty() {
        assert!(find_binary("").is_none());
        assert!(find_binary("   ").is_none());
        assert!(find_binary("omegaz-definitely-not-a-real-binary-xyz").is_none());
    }
}
