//! Built-in, read-only developer tools for agents that don't bring their own (model APIs
//! such as Ollama, Anthropic, OpenAI, Gemini). CLI agents like Claude Code read files and
//! run commands themselves, so these are only registered for model APIs.
//!
//! Every tool runs inside one root folder (the workspace, or a Cowork sandbox), can't
//! reach outside it, and never writes: that is why they are auto-approved.

use std::fs;
use std::path::{Component, Path, PathBuf};
use std::time::Duration;

use anyhow::{Context, Result, bail};
use serde_json::Value;
use tokio::time::timeout;

use crate::coding::search_repo;
use crate::mods::ModToolSpec;
use crate::tools::ToolOutput;

/// `ModToolSpec::command` of a built-in tool: it is run in-process, never spawned.
pub const BUILTIN_COMMAND: &str = "omegaz:builtin";

/// `read_file_range` returns at most this many lines per call.
const MAX_READ_LINES: usize = 400;
/// `search_code` returns at most this many matches.
const MAX_SEARCH_RESULTS: usize = 60;
const MAX_LOG_ENTRIES: usize = 50;
const GIT_TIMEOUT_SECS: u64 = 15;
/// `AGENTS.md` is cut to this many chars before it goes into the system prompt: long
/// context files cost tokens on every turn without making agents more successful.
pub const AGENTS_MD_MAX_CHARS: usize = 4_000;

/// (name, description shown to the model)
const BUILTINS: &[(&str, &str)] = &[
    (
        "read_file_range",
        "Read lines of a text file in the workspace. Input JSON: {\"path\": \"src/main.rs\", \"start_line\": 1, \"end_line\": 120}. Lines are numbered; at most 400 per call.",
    ),
    (
        "search_code",
        "Case-insensitive text search across the workspace (respects .gitignore). Input JSON: {\"pattern\": \"fn main\", \"glob\": \"*.rs\"} (glob optional).",
    ),
    (
        "git_status",
        "Show `git status --short --branch` for the workspace. No input.",
    ),
    (
        "git_diff",
        "Show uncommitted changes (`git diff`). Input JSON: {\"path\": \"src/lib.rs\"} to limit to one path (optional).",
    ),
    (
        "git_log",
        "Show recent commits, one line each. Input JSON: {\"limit\": 10} (optional, max 50).",
    ),
];

pub fn is_builtin(name: &str) -> bool {
    BUILTINS.iter().any(|(n, _)| *n == name)
}

/// Specs to register in a [`crate::tools::ToolRegistry`]; all read-only and auto-approved.
pub fn builtin_specs() -> Vec<ModToolSpec> {
    BUILTINS
        .iter()
        .map(|(name, description)| ModToolSpec {
            name: (*name).to_string(),
            description: (*description).to_string(),
            command: BUILTIN_COMMAND.to_string(),
            args: Vec::new(),
            require_approval: false,
        })
        .collect()
}

/// Runs a built-in tool. Bad input (missing path, path outside the root…) comes back as a
/// failed [`ToolOutput`] the model can read and correct, not as an error.
pub async fn run_builtin(name: &str, input: &str, root: &Path) -> Result<ToolOutput> {
    let args = parse_input(input);
    let result = match name {
        "read_file_range" => read_file_range(root, &args),
        "search_code" => search_code(root, &args),
        "git_status" => git(root, &["status", "--short", "--branch"]).await,
        "git_diff" => match opt_str(&args, "path") {
            // a bad path must come back as a readable failure, so no `?` here
            Some(path) => match safe_relative(root, &path) {
                Ok(rel) => git(root, &["diff", "--", &rel.to_string_lossy()]).await,
                Err(e) => Err(e),
            },
            None => git(root, &["diff"]).await,
        },
        "git_log" => {
            let limit = opt_u64(&args, "limit")
                .unwrap_or(10)
                .clamp(1, MAX_LOG_ENTRIES as u64);
            git(root, &["log", "--oneline", &format!("-{limit}")]).await
        }
        other => bail!("'{other}' is not a built-in tool"),
    };
    Ok(result.unwrap_or_else(|e| ToolOutput {
        stdout: String::new(),
        stderr: format!("{e:#}"),
        success: false,
    }))
}

/// The workspace's `AGENTS.md`, ready to append to a system prompt (cut to `max_chars`),
/// or `None` when there is none or it is empty.
pub fn load_agents_md(root: &Path, max_chars: usize) -> Option<String> {
    let text = fs::read_to_string(root.join("AGENTS.md")).ok()?;
    let text = text.trim();
    if text.is_empty() {
        return None;
    }
    let total = text.chars().count();
    let body: String = text.chars().take(max_chars).collect();
    let note = if total > max_chars {
        format!(
            "\n\n[AGENTS.md is {total} chars; only the first {max_chars} are included. Use read_file_range on AGENTS.md for the rest.]"
        )
    } else {
        String::new()
    };
    Some(format!(
        "# Project instructions (from AGENTS.md in the workspace)\n{body}{note}"
    ))
}

/// Input is usually a JSON object; plain text is taken as the main argument
/// (`path` for reads and diffs, `pattern` for searches).
fn parse_input(input: &str) -> Value {
    let trimmed = input.trim();
    if trimmed.is_empty() {
        return Value::Object(Default::default());
    }
    match serde_json::from_str::<Value>(trimmed) {
        Ok(v @ Value::Object(_)) => v,
        _ => serde_json::json!({ "path": trimmed, "pattern": trimmed }),
    }
}

fn opt_str(args: &Value, key: &str) -> Option<String> {
    args.get(key)
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(ToString::to_string)
}

fn opt_u64(args: &Value, key: &str) -> Option<u64> {
    let v = args.get(key)?;
    v.as_u64()
        .or_else(|| v.as_str().and_then(|s| s.trim().parse().ok()))
}

/// `path` relative to `root`, refusing absolute paths outside it, `..` escapes and
/// symlinks that lead out of the root.
pub(crate) fn safe_relative(root: &Path, path: &str) -> Result<PathBuf> {
    let candidate = Path::new(path);
    let rel = if candidate.is_absolute() {
        candidate
            .strip_prefix(root)
            .map(Path::to_path_buf)
            .with_context(|| format!("{path} is outside the workspace"))?
    } else {
        candidate.to_path_buf()
    };
    if rel.components().any(|c| matches!(c, Component::ParentDir)) {
        bail!("{path}: '..' is not allowed, paths stay inside the workspace");
    }
    let full = root.join(&rel);
    if let (Ok(real_root), Ok(real)) = (
        crate::platform::canonicalize_clean(root),
        crate::platform::canonicalize_clean(&full),
    ) && !real.starts_with(&real_root)
    {
        bail!("{path} points outside the workspace");
    }
    Ok(rel)
}

fn read_file_range(root: &Path, args: &Value) -> Result<ToolOutput> {
    let path = opt_str(args, "path").context("read_file_range needs a \"path\"")?;
    let rel = safe_relative(root, &path)?;
    let full = root.join(&rel);
    let bytes = fs::read(&full).with_context(|| format!("can't read {path}"))?;
    if bytes.contains(&0) {
        bail!("{path} looks like a binary file");
    }
    let text = String::from_utf8_lossy(&bytes);
    let lines: Vec<&str> = text.lines().collect();
    let total = lines.len();
    let start = opt_u64(args, "start_line").unwrap_or(1).max(1) as usize;
    let wanted_end = opt_u64(args, "end_line")
        .map(|e| e as usize)
        .unwrap_or(start + MAX_READ_LINES - 1);
    let end = wanted_end.min(start + MAX_READ_LINES - 1).min(total.max(1));
    if total == 0 {
        return Ok(ToolOutput {
            stdout: format!("{path} is empty"),
            stderr: String::new(),
            success: true,
        });
    }
    if start > total {
        bail!("{path} has {total} lines; start_line {start} is past the end");
    }
    let width = end.to_string().len();
    let mut out = format!("{path} (lines {start}-{end} of {total})\n");
    for (i, line) in lines[start - 1..end].iter().enumerate() {
        out.push_str(&format!("{:>width$} | {line}\n", start + i));
    }
    if end < total {
        out.push_str(&format!(
            "[{} more lines; ask for start_line {}]\n",
            total - end,
            end + 1
        ));
    }
    Ok(ToolOutput {
        stdout: out,
        stderr: String::new(),
        success: true,
    })
}

fn search_code(root: &Path, args: &Value) -> Result<ToolOutput> {
    let pattern = opt_str(args, "pattern").context("search_code needs a \"pattern\"")?;
    let glob = opt_str(args, "glob");
    // search more than we show, so a glob filter still has enough to pick from
    let matches = search_repo(root, &pattern, MAX_SEARCH_RESULTS * 10)?;
    let mut shown = 0;
    let mut out = String::new();
    for m in matches {
        if let Some(g) = &glob
            && !glob_matches(g, &m.path)
        {
            continue;
        }
        if shown == MAX_SEARCH_RESULTS {
            out.push_str(&format!(
                "[stopped at {MAX_SEARCH_RESULTS} matches; narrow the pattern or glob]\n"
            ));
            break;
        }
        out.push_str(&format!(
            "{}:{}: {}\n",
            m.path.display(),
            m.line_number,
            m.line.trim()
        ));
        shown += 1;
    }
    if shown == 0 {
        out = format!("No matches for \"{pattern}\".");
    }
    Ok(ToolOutput {
        stdout: out,
        stderr: String::new(),
        success: true,
    })
}

/// Minimal glob: `*` matches any run of characters; a pattern without `/` is matched
/// against the file name, one with `/` against the whole relative path.
fn glob_matches(glob: &str, path: &Path) -> bool {
    let target = if glob.contains('/') {
        path.to_string_lossy().replace('\\', "/")
    } else {
        path.file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default()
    };
    wildcard(glob.as_bytes(), target.as_bytes())
}

fn wildcard(p: &[u8], s: &[u8]) -> bool {
    match (p.first(), s.first()) {
        (None, None) => true,
        (Some(b'*'), _) => wildcard(&p[1..], s) || (!s.is_empty() && wildcard(p, &s[1..])),
        (Some(a), Some(b)) if a == b || *a == b'?' => wildcard(&p[1..], &s[1..]),
        _ => false,
    }
}

async fn git(root: &Path, args: &[&str]) -> Result<ToolOutput> {
    let mut cmd = tokio::process::Command::from(crate::platform::std_command("git"));
    cmd.arg("-C")
        .arg(root)
        .args(args)
        .env("GIT_PAGER", "cat")
        .env("GIT_OPTIONAL_LOCKS", "0")
        .kill_on_drop(true);
    let output = timeout(Duration::from_secs(GIT_TIMEOUT_SECS), cmd.output())
        .await
        .context("git took too long")?
        .context("can't run git")?;
    let stdout = String::from_utf8_lossy(&output.stdout).into_owned();
    Ok(ToolOutput {
        stdout: if stdout.trim().is_empty() && output.status.success() {
            "(no output)".to_string()
        } else {
            stdout
        },
        stderr: String::from_utf8_lossy(&output.stderr).into_owned(),
        success: output.status.success(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_root(tag: &str) -> PathBuf {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let dir = std::env::temp_dir().join(format!("omegaz-devtools-{tag}-{nanos}"));
        fs::create_dir_all(dir.join("src")).unwrap();
        dir
    }

    #[tokio::test]
    async fn read_file_range_numbers_lines_and_pages() {
        let root = temp_root("read");
        let body: String = (1..=10).map(|i| format!("line {i}\n")).collect();
        fs::write(root.join("src/a.txt"), body).unwrap();

        let out = run_builtin(
            "read_file_range",
            r#"{"path":"src/a.txt","start_line":3,"end_line":4}"#,
            &root,
        )
        .await
        .unwrap();
        assert!(out.success);
        assert!(out.stdout.contains("lines 3-4 of 10"));
        assert!(out.stdout.contains("3 | line 3"));
        assert!(!out.stdout.contains("5 | line 5"));
        assert!(out.stdout.contains("ask for start_line 5"));

        // plain text input is taken as the path
        let whole = run_builtin("read_file_range", "src/a.txt", &root)
            .await
            .unwrap();
        assert!(whole.stdout.contains("10 | line 10"));
        let _ = fs::remove_dir_all(&root);
    }

    #[tokio::test]
    async fn paths_cannot_leave_the_root() {
        let root = temp_root("escape");
        for input in [
            r#"{"path":"../secret"}"#,
            r#"{"path":"/etc/passwd"}"#,
            r#"{"path":"src/../../x"}"#,
        ] {
            let out = run_builtin("read_file_range", input, &root).await.unwrap();
            assert!(!out.success, "{input} must be refused");
        }
        #[cfg(unix)]
        {
            std::os::unix::fs::symlink("/etc", root.join("src/link")).unwrap();
            let out = run_builtin("read_file_range", r#"{"path":"src/link/hosts"}"#, &root)
                .await
                .unwrap();
            assert!(!out.success, "symlink out of the root must be refused");
        }
        let _ = fs::remove_dir_all(&root);
    }

    #[tokio::test]
    async fn search_code_filters_by_glob() {
        let root = temp_root("search");
        fs::write(root.join("src/lib.rs"), "fn needle() {}\n").unwrap();
        fs::write(root.join("src/notes.md"), "needle in docs\n").unwrap();

        let all = run_builtin("search_code", r#"{"pattern":"NEEDLE"}"#, &root)
            .await
            .unwrap();
        assert!(all.stdout.contains("lib.rs:1"));
        assert!(all.stdout.contains("notes.md:1"));

        let rs = run_builtin(
            "search_code",
            r#"{"pattern":"needle","glob":"*.rs"}"#,
            &root,
        )
        .await
        .unwrap();
        assert!(rs.stdout.contains("lib.rs"));
        assert!(!rs.stdout.contains("notes.md"));

        let none = run_builtin("search_code", r#"{"pattern":"zzz"}"#, &root)
            .await
            .unwrap();
        assert!(none.stdout.contains("No matches"));
        let _ = fs::remove_dir_all(&root);
    }

    #[tokio::test]
    async fn git_tools_run_read_only_in_the_root() {
        let root = temp_root("git");
        let run = |args: &[&str]| {
            crate::platform::std_command("git")
                .arg("-C")
                .arg(&root)
                .args(args)
                .output()
                .unwrap()
        };
        run(&["init", "-q"]);
        run(&["config", "user.email", "t@example.com"]);
        run(&["config", "user.name", "t"]);
        fs::write(root.join("src/lib.rs"), "one\n").unwrap();
        run(&["add", "."]);
        run(&["commit", "-qm", "first commit"]);
        fs::write(root.join("src/lib.rs"), "two\n").unwrap();

        let status = run_builtin("git_status", "", &root).await.unwrap();
        assert!(status.stdout.contains("src/lib.rs"));
        let diff = run_builtin("git_diff", r#"{"path":"src/lib.rs"}"#, &root)
            .await
            .unwrap();
        assert!(diff.stdout.contains("+two"));
        let log = run_builtin("git_log", r#"{"limit":"5"}"#, &root)
            .await
            .unwrap();
        assert!(log.stdout.contains("first commit"));
        let escaped = run_builtin("git_diff", r#"{"path":"../x"}"#, &root)
            .await
            .unwrap();
        assert!(!escaped.success);
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn agents_md_is_loaded_and_capped() {
        let root = temp_root("agents");
        assert!(load_agents_md(&root, 100).is_none());
        fs::write(root.join("AGENTS.md"), "Run `cargo test`.\n").unwrap();
        let short = load_agents_md(&root, 100).unwrap();
        assert!(short.contains("Run `cargo test`."));
        assert!(!short.contains("only the first"));

        fs::write(root.join("AGENTS.md"), "x".repeat(500)).unwrap();
        let capped = load_agents_md(&root, 100).unwrap();
        assert!(capped.contains("only the first 100"));
        assert!(!capped.contains(&"x".repeat(101)));
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn wildcard_globs() {
        assert!(glob_matches("*.rs", Path::new("src/lib.rs")));
        assert!(!glob_matches("*.rs", Path::new("src/lib.ts")));
        assert!(glob_matches("src/*.rs", Path::new("src/lib.rs")));
        assert!(glob_matches("lib.?s", Path::new("a/lib.ts")));
    }
}
