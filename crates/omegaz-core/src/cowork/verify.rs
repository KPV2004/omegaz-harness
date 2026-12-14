//! Cowork verification gate: after the last step, run the project's checks (tests,
//! build…) in the sandbox. A failure becomes a "fix" step with the error summary, up to
//! `max_fix_attempts` times, before the task goes to review.
//!
//! Commands come from `<workspace>/.omegaz/verify.toml`, or are detected from
//! `Cargo.toml` / `package.json`. They run code the agent just wrote, so the desktop app
//! asks before each one, through the same Allow / Deny prompt as the agent's commands.

use std::fs;
use std::path::Path;
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};
use tokio::process::Command;
use tokio::time::timeout;

pub const VERIFY_FILE: &str = ".omegaz/verify.toml";
const DEFAULT_MAX_FIX_ATTEMPTS: usize = 2;
const DEFAULT_TIMEOUT_SECS: u64 = 120;
/// A detected `cargo test` in a fresh sandbox builds from scratch (`target/` isn't copied).
const DETECTED_CARGO_TIMEOUT_SECS: u64 = 600;
/// How much of a command's output is kept (its tail: errors and summaries are at the end).
const OUTPUT_TAIL_CHARS: usize = 4_000;
/// How much of each failure goes into the fix step.
const SUMMARY_TAIL_CHARS: usize = 2_500;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct VerifyConfig {
    pub commands: Vec<String>,
    #[serde(default = "default_attempts")]
    pub max_fix_attempts: usize,
    #[serde(default = "default_timeout")]
    pub timeout_secs: u64,
}

fn default_attempts() -> usize {
    DEFAULT_MAX_FIX_ATTEMPTS
}

fn default_timeout() -> u64 {
    DEFAULT_TIMEOUT_SECS
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum VerifySource {
    /// `.omegaz/verify.toml`
    File,
    /// guessed from Cargo.toml / package.json
    Detected,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct VerifyResult {
    pub command: String,
    pub success: bool,
    pub exit_code: Option<i32>,
    pub timed_out: bool,
    pub duration_ms: u64,
    /// last part of stdout + stderr, ANSI colours removed
    pub output_tail: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum VerificationStatus {
    Running,
    Passed,
    /// failed and out of fix attempts: the task goes to review flagged
    Failed,
    /// failed, a fix step was added
    Fixing,
    /// the user denied a command, or there was nothing to verify
    Skipped,
}

/// Shown in the Cowork view; stored on the task.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct VerificationState {
    pub status: VerificationStatus,
    pub source: VerifySource,
    /// verification runs so far (the first run plus one per fix attempt)
    pub runs: usize,
    pub max_fix_attempts: usize,
    pub results: Vec<VerifyResult>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
}

/// The checks for `workspace`: `.omegaz/verify.toml` wins; otherwise detected from the
/// project files. `None` when there is nothing to run.
pub fn load_verify_config(workspace: &Path) -> Option<(VerifyConfig, VerifySource)> {
    let file = workspace.join(VERIFY_FILE);
    if let Ok(raw) = fs::read_to_string(&file) {
        return match toml::from_str::<VerifyConfig>(&raw) {
            Ok(cfg) if !cfg.commands.iter().all(|c| c.trim().is_empty()) => {
                Some((clean(cfg), VerifySource::File))
            }
            Ok(_) => None,
            Err(e) => {
                tracing::warn!("ignoring {}: {e}", file.display());
                detect(workspace).map(|c| (c, VerifySource::Detected))
            }
        };
    }
    detect(workspace).map(|c| (c, VerifySource::Detected))
}

fn clean(mut cfg: VerifyConfig) -> VerifyConfig {
    cfg.commands = cfg
        .commands
        .into_iter()
        .map(|c| c.trim().to_string())
        .filter(|c| !c.is_empty())
        .collect();
    cfg.max_fix_attempts = cfg.max_fix_attempts.min(5);
    cfg.timeout_secs = cfg.timeout_secs.clamp(5, 3_600);
    cfg
}

fn detect(workspace: &Path) -> Option<VerifyConfig> {
    if workspace.join("Cargo.toml").is_file() {
        return Some(VerifyConfig {
            commands: vec!["cargo test".to_string()],
            max_fix_attempts: DEFAULT_MAX_FIX_ATTEMPTS,
            timeout_secs: DETECTED_CARGO_TIMEOUT_SECS,
        });
    }
    let pkg = fs::read_to_string(workspace.join("package.json")).ok()?;
    let pkg: serde_json::Value = serde_json::from_str(&pkg).ok()?;
    let scripts = pkg.get("scripts")?;
    let real_test = scripts
        .get("test")
        .and_then(|t| t.as_str())
        .is_some_and(|t| !t.contains("no test specified"));
    let command = if real_test {
        "npm test"
    } else if scripts.get("build").is_some() {
        "npm run build"
    } else {
        return None;
    };
    Some(VerifyConfig {
        commands: vec![command.to_string()],
        max_fix_attempts: DEFAULT_MAX_FIX_ATTEMPTS,
        timeout_secs: DEFAULT_TIMEOUT_SECS,
    })
}

/// Runs one command through the platform shell in `cwd`.
pub async fn run_verify_command(command: &str, cwd: &Path, timeout_secs: u64) -> VerifyResult {
    let started = Instant::now();
    let mut cmd = if cfg!(windows) {
        let mut c = Command::new("cmd");
        c.arg("/C").arg(command);
        c
    } else {
        let mut c = Command::new("sh");
        c.arg("-c").arg(command);
        c
    };
    crate::platform::hide_window_tokio(&mut cmd);
    cmd.current_dir(cwd)
        .env("CI", "1")
        .env("NO_COLOR", "1")
        .env("CARGO_TERM_COLOR", "never")
        .kill_on_drop(true);

    let (success, exit_code, timed_out, raw) =
        match timeout(Duration::from_secs(timeout_secs), cmd.output()).await {
            Ok(Ok(out)) => {
                let mut text = String::from_utf8_lossy(&out.stdout).into_owned();
                text.push_str(&String::from_utf8_lossy(&out.stderr));
                (out.status.success(), out.status.code(), false, text)
            }
            Ok(Err(e)) => (
                false,
                None,
                false,
                format!("could not start `{command}`: {e}"),
            ),
            Err(_) => (
                false,
                None,
                true,
                format!("`{command}` did not finish within {timeout_secs}s and was stopped"),
            ),
        };
    VerifyResult {
        command: command.to_string(),
        success,
        exit_code,
        timed_out,
        duration_ms: started.elapsed().as_millis() as u64,
        output_tail: tail(&strip_ansi(&raw), OUTPUT_TAIL_CHARS),
    }
}

/// What the fix step tells the agent: each failed command with the end of its output.
pub fn failure_summary(results: &[VerifyResult]) -> String {
    let mut out = String::from(
        "The verification checks failed after the last step. Fix the cause in the code \
         (don't weaken or skip the checks), keeping the change small.\n",
    );
    for r in results.iter().filter(|r| !r.success) {
        let how = if r.timed_out {
            "timed out".to_string()
        } else {
            match r.exit_code {
                Some(code) => format!("exit code {code}"),
                None => "failed to run".to_string(),
            }
        };
        out.push_str(&format!(
            "\n## `{}` ({how})\n```\n{}\n```\n",
            r.command,
            tail(&r.output_tail, SUMMARY_TAIL_CHARS).trim()
        ));
    }
    out
}

fn tail(text: &str, max_chars: usize) -> String {
    let total = text.chars().count();
    if total <= max_chars {
        return text.to_string();
    }
    let kept: String = text.chars().skip(total - max_chars).collect();
    format!("[... {} earlier chars cut ...]\n{kept}", total - max_chars)
}

/// Removes ANSI escape sequences (colours, cursor moves) from tool output.
fn strip_ansi(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut chars = text.chars().peekable();
    while let Some(c) = chars.next() {
        if c == '\u{1b}' {
            if chars.peek() == Some(&'[') {
                chars.next();
                // CSI: parameters until a final byte in @..~
                for n in chars.by_ref() {
                    if ('@'..='~').contains(&n) {
                        break;
                    }
                }
            } else {
                chars.next();
            }
            continue;
        }
        out.push(c);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    fn temp_ws(tag: &str) -> PathBuf {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let dir = std::env::temp_dir().join(format!("omegaz-verify-{tag}-{nanos}"));
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn verify_file_wins_and_gets_defaults() {
        let ws = temp_ws("file");
        fs::write(ws.join("Cargo.toml"), "[package]\n").unwrap();
        fs::create_dir_all(ws.join(".omegaz")).unwrap();
        fs::write(
            ws.join(VERIFY_FILE),
            "commands = [\"make check\", \"  \"]\n",
        )
        .unwrap();
        let (cfg, source) = load_verify_config(&ws).unwrap();
        assert_eq!(source, VerifySource::File);
        assert_eq!(cfg.commands, vec!["make check"]);
        assert_eq!(cfg.max_fix_attempts, 2);
        assert_eq!(cfg.timeout_secs, 120);
        let _ = fs::remove_dir_all(&ws);
    }

    #[test]
    fn detects_cargo_and_npm_projects() {
        let rust = temp_ws("rust");
        fs::write(rust.join("Cargo.toml"), "[package]\n").unwrap();
        let (cfg, source) = load_verify_config(&rust).unwrap();
        assert_eq!(source, VerifySource::Detected);
        assert_eq!(cfg.commands, vec!["cargo test"]);
        assert_eq!(cfg.timeout_secs, 600);

        let npm = temp_ws("npm");
        fs::write(
            npm.join("package.json"),
            r#"{"scripts":{"test":"echo \"Error: no test specified\" && exit 1","build":"vite build"}}"#,
        )
        .unwrap();
        assert_eq!(
            load_verify_config(&npm).unwrap().0.commands,
            vec!["npm run build"]
        );

        let empty = temp_ws("empty");
        assert!(load_verify_config(&empty).is_none());
        for d in [rust, npm, empty] {
            let _ = fs::remove_dir_all(d);
        }
    }

    #[tokio::test]
    async fn runs_commands_and_reports_failures_and_timeouts() {
        let ws = temp_ws("run");
        let ok = run_verify_command("echo fine", &ws, 10).await;
        assert!(ok.success);
        assert!(ok.output_tail.contains("fine"));

        let bad = run_verify_command("echo broken >&2; exit 3", &ws, 10).await;
        assert!(!bad.success);
        assert_eq!(bad.exit_code, Some(3));
        assert!(bad.output_tail.contains("broken"));

        let slow = run_verify_command("sleep 5", &ws, 1).await;
        assert!(slow.timed_out && !slow.success);

        let summary = failure_summary(&[ok, bad, slow]);
        assert!(summary.contains("exit code 3"));
        assert!(summary.contains("timed out"));
        assert!(
            !summary.contains("echo fine"),
            "passing commands are left out"
        );
        let _ = fs::remove_dir_all(&ws);
    }

    #[test]
    fn strips_ansi_and_keeps_the_tail() {
        assert_eq!(strip_ansi("\u{1b}[31merror\u{1b}[0m: x"), "error: x");
        let long = "a".repeat(10) + &"b".repeat(10);
        let t = tail(&long, 5);
        assert!(t.ends_with("bbbbb") && t.contains("15 earlier chars cut"));
    }
}
