//! Tool-permission prompts from agentic CLI providers (Claude Code), shown as an
//! Allow / Always allow / Deny card in the chat.
//!
//! Flow: the CLI asks (`can_use_tool`) → [`chat_permission_handler`] checks the
//! profile's saved "always allow" rules → otherwise emits a `permissionRequest` event
//! and waits → the UI calls [`respond_permission`] → the CLI continues.

use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use omegaz_core::config;
pub use omegaz_core::cowork::PermissionLevel;
use omegaz_core::llm::{PermissionDecision, PermissionHandler, PermissionRequest};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use tokio::sync::oneshot;

/// What the handler tells the UI. Chat and Cowork wrap these in their own event types.
pub enum PermissionEvent {
    /// waiting for `respond_permission(id, …)`
    Request {
        id: String,
        provider: String,
        tool: String,
        detail: Option<String>,
        description: Option<String>,
        input: Value,
        always_label: Option<String>,
        /// what "Always allow" would remember, in words, e.g. `"npm test" with any arguments …`
        always_scope: Option<String>,
    },
    /// allowed by a saved "always allow" rule
    Auto {
        tool: String,
        detail: Option<String>,
    },
}

pub type PermissionEmitter = Arc<dyn Fn(PermissionEvent) + Send + Sync>;

/// Tools that run shell commands: "always allow" is scoped to the command's prefix.
const SHELL_TOOLS: &[&str] = &["Bash", "PowerShell"];

/// Requests waiting for the user's answer, keyed by our own id.
#[derive(Default, Clone)]
pub struct PermissionBroker {
    pending: Arc<Mutex<HashMap<String, oneshot::Sender<Answer>>>>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Answer {
    Allow,
    /// allow and remember for this profile
    Always,
    Deny,
}

/// A remembered "always allow". `command_prefix` only applies to shell tools.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PermissionRule {
    pub tool: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub command_prefix: Option<String>,
}

#[derive(Debug, Default, Serialize, Deserialize)]
struct RuleFile {
    #[serde(default)]
    rules: Vec<PermissionRule>,
}

/// Removes the pending entry if the turn is cancelled while waiting.
struct PendingGuard {
    pending: Arc<Mutex<HashMap<String, oneshot::Sender<Answer>>>>,
    id: String,
}

impl Drop for PendingGuard {
    fn drop(&mut self) {
        if let Ok(mut map) = self.pending.lock() {
            map.remove(&self.id);
        }
    }
}

fn err(e: impl std::fmt::Display) -> String {
    format!("{e:#}")
}

fn resolve_profile(home: &Path, profile: &str) -> String {
    let p = profile.trim();
    if !p.is_empty() {
        return p.to_string();
    }
    config::load_config(home)
        .map(|c| c.default_profile)
        .unwrap_or_else(|_| "default".to_string())
}

fn rules_path(home: &Path, profile: &str) -> PathBuf {
    home.join("profiles")
        .join(resolve_profile(home, profile))
        .join("permissions.json")
}

fn load_rules(path: &Path) -> Vec<PermissionRule> {
    fs::read_to_string(path)
        .ok()
        .and_then(|s| serde_json::from_str::<RuleFile>(&s).ok())
        .map(|f| f.rules)
        .unwrap_or_default()
}

fn save_rules(path: &Path, rules: &[PermissionRule]) -> Result<(), String> {
    if let Some(dir) = path.parent() {
        fs::create_dir_all(dir).map_err(err)?;
    }
    let body = serde_json::to_string_pretty(&RuleFile {
        rules: rules.to_vec(),
    })
    .map_err(err)?;
    let tmp = path.with_extension("json.tmp");
    fs::write(&tmp, body).map_err(err)?;
    fs::rename(&tmp, path).map_err(err)
}

fn shell_command(input: &Value) -> Option<&str> {
    input.get("command").and_then(Value::as_str).map(str::trim)
}

/// Commands that chain or redirect can't be safely matched by prefix.
fn is_compound(command: &str) -> bool {
    command.contains([';', '|', '&', '>', '<', '`', '\n']) || command.contains("$(")
}

/// The rule "Always allow" would save for this request: shell tools remember the
/// first two words (`cargo test`, `npm run`), other tools the tool itself.
/// None when the request can't be safely generalised.
pub fn rule_for(tool: &str, input: &Value) -> Option<PermissionRule> {
    if SHELL_TOOLS.contains(&tool) {
        let cmd = shell_command(input)?;
        if cmd.is_empty() || is_compound(cmd) {
            return None;
        }
        let prefix = cmd.split_whitespace().take(2).collect::<Vec<_>>().join(" ");
        return Some(PermissionRule {
            tool: tool.to_string(),
            command_prefix: Some(prefix),
        });
    }
    Some(PermissionRule {
        tool: tool.to_string(),
        command_prefix: None,
    })
}

pub fn rule_matches(rule: &PermissionRule, tool: &str, input: &Value) -> bool {
    if rule.tool != tool {
        return false;
    }
    match &rule.command_prefix {
        None => true,
        Some(prefix) => shell_command(input).is_some_and(|cmd| {
            !is_compound(cmd)
                && (cmd == prefix
                    || cmd
                        .strip_prefix(prefix.as_str())
                        .is_some_and(|rest| rest.starts_with(char::is_whitespace)))
        }),
    }
}

/// Human label for the "Always allow" button, e.g. `Always allow "cargo test"`.
/// No trailing "…": it read as truncated text, not as "any arguments" (the scope line says that).
fn always_label(rule: &PermissionRule) -> String {
    match &rule.command_prefix {
        Some(prefix) => format!("Always allow \"{prefix}\""),
        None => format!("Always allow {}", rule.tool),
    }
}

/// The sentence under the buttons that says exactly what "Always allow" would remember,
/// so the scope is visible without hovering.
fn always_scope(rule: &PermissionRule, profile: &str) -> String {
    let what = match &rule.command_prefix {
        Some(prefix) => format!("\"{prefix}\" with any arguments"),
        None => format!("every {} request", rule.tool),
    };
    format!("Always allow: {what}, in profile \"{profile}\", without asking again.")
}

/// Tools that only write files (no command execution).
const EDIT_TOOLS: &[&str] = &["Write", "Edit", "MultiEdit", "NotebookEdit"];

/// Check whether `target` is inside `root`, stripping any `\\?\` verbatim prefix and
/// comparing case-insensitively on Windows.
fn path_starts_with(target: &Path, root: &Path) -> bool {
    path_starts_with_inner(target, root, cfg!(windows))
}

fn path_starts_with_inner(target: &Path, root: &Path, case_insensitive: bool) -> bool {
    let target_clean = omegaz_core::platform::strip_verbatim(target.to_path_buf());
    let root_clean = omegaz_core::platform::strip_verbatim(root.to_path_buf());
    if !case_insensitive {
        return target_clean.starts_with(&root_clean);
    }
    let is_unc = |p: &Path| p.to_string_lossy().starts_with(r"\\");
    if is_unc(&target_clean) != is_unc(&root_clean) {
        return false;
    }
    let norm = |p: &Path| -> Vec<String> {
        p.to_string_lossy()
            .split(['/', '\\'])
            .filter(|s| !s.is_empty() && *s != ".")
            .map(|s| s.to_ascii_lowercase())
            .collect()
    };
    let target_parts = norm(&target_clean);
    let root_parts = norm(&root_clean);
    !root_parts.is_empty()
        && target_parts.len() >= root_parts.len()
        && target_parts[..root_parts.len()] == root_parts[..]
}

/// A file-edit tool whose target is inside `root` (no `..` escapes).
pub fn is_edit_inside(tool: &str, input: &Value, root: &Path) -> bool {
    if !EDIT_TOOLS.contains(&tool) {
        return false;
    }
    let Some(raw) = input
        .get("file_path")
        .or_else(|| input.get("notebook_path"))
        .and_then(Value::as_str)
    else {
        return false;
    };
    let target = omegaz_core::platform::strip_verbatim(PathBuf::from(raw));
    if !target.is_absolute()
        || target
            .components()
            .any(|c| matches!(c, std::path::Component::ParentDir))
    {
        return false;
    }
    let canonical_root = omegaz_core::platform::canonicalize_clean(root)
        .unwrap_or_else(|_| omegaz_core::platform::strip_verbatim(root.to_path_buf()));
    path_starts_with(&target, root) || path_starts_with(&target, &canonical_root)
}

/// What a turn or Cowork step may do without asking (see [`PermissionLevel`]).
#[derive(Debug, Clone)]
pub struct PermissionPolicy {
    pub level: PermissionLevel,
    /// the Cowork sandbox copy, when there is one: edits (and, at Full, commands) are
    /// only waved through inside it
    pub sandbox: Option<PathBuf>,
}

impl PermissionPolicy {
    /// Chat and anything outside Cowork: saved "Always allow" rules apply, the rest asks.
    pub fn standard() -> Self {
        Self {
            level: PermissionLevel::Half,
            sandbox: None,
        }
    }

    /// A Cowork task: its level, with Full falling back to Half without a sandbox.
    pub fn cowork(level: PermissionLevel, sandbox: Option<PathBuf>) -> Self {
        Self {
            level: level.effective(sandbox.is_some()),
            sandbox,
        }
    }
}

/// What the policy says before saved rules or the user are consulted.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Verdict {
    Allow,
    Deny(String),
    /// ask the user (saved "Always allow" rules may still answer, except at Ask)
    Ask,
}

fn decide(policy: &PermissionPolicy, tool: &str, input: &Value) -> Verdict {
    let is_edit = EDIT_TOOLS.contains(&tool);
    let is_shell = SHELL_TOOLS.contains(&tool);
    match policy.level {
        PermissionLevel::ReadOnly if is_edit || is_shell => Verdict::Deny(
            "This Cowork task is read-only: changing files and running commands are turned \
             off. Read and explain instead, or say what you would change."
                .to_string(),
        ),
        PermissionLevel::ReadOnly | PermissionLevel::Ask => Verdict::Ask,
        PermissionLevel::Half | PermissionLevel::Full if is_edit => match &policy.sandbox {
            Some(root) if is_edit_inside(tool, input, root) => Verdict::Allow,
            _ => Verdict::Ask,
        },
        PermissionLevel::Full if is_shell => match (&policy.sandbox, shell_command(input)) {
            (Some(root), Some(cmd)) if risky_command_reason(cmd, root).is_none() => Verdict::Allow,
            _ => Verdict::Ask,
        },
        PermissionLevel::Half | PermissionLevel::Full => Verdict::Ask,
    }
}

/// Programs that act outside the project, publish, or change the machine: at Full they
/// still ask first.
const RISKY_PROGRAMS: &[&str] = &[
    "sudo",
    "su",
    "doas",
    "dd",
    "mkfs",
    "diskutil",
    "shutdown",
    "reboot",
    "halt",
    "kill",
    "killall",
    "pkill",
    "launchctl",
    "systemctl",
    "crontab",
    "chown",
    "chmod",
    "ssh",
    "scp",
    "sftp",
    "rsync",
    "curl",
    "wget",
    "open",
    "osascript",
    "security",
    "defaults",
    "docker",
    "brew",
    "eval",
    "exec",
    "source",
    // Windows shells, privilege/registry/service/system/package/network tools
    "powershell",
    "pwsh",
    "cmd",
    "runas",
    "reg",
    "regedit",
    "schtasks",
    "sc",
    "net",
    "netsh",
    "taskkill",
    "wmic",
    "icacls",
    "takeown",
    "format",
    "diskpart",
    "bcdedit",
    "winget",
    "choco",
    "scoop",
    "msiexec",
    "iwr",
    "irm",
    "start-process",
    "set-executionpolicy",
];

/// `program subcommand` pairs that publish or reach outside the sandbox.
const RISKY_SUBCOMMANDS: &[(&str, &str)] = &[
    ("git", "push"),
    ("git", "remote"),
    ("git", "config"),
    ("npm", "publish"),
    ("npm", "login"),
    ("pnpm", "publish"),
    ("yarn", "publish"),
    ("cargo", "publish"),
    ("cargo", "login"),
    ("cargo", "install"),
    ("pip", "install"),
    ("gh", "pr"),
    ("gh", "release"),
    ("gh", "repo"),
];

/// True when `token` already looks like a Windows drive (`C:...`) or UNC (`\\...`) path,
/// so `\` should be kept literally instead of acting as a POSIX escape character.
fn is_windows_path_token(token: &str, next_is_backslash: bool) -> bool {
    let bytes = token.as_bytes();
    if bytes.len() >= 2 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':' {
        return true;
    }
    if token.starts_with(r"\\") {
        return true;
    }
    next_is_backslash && (token.is_empty() || token == "\\")
}

/// Split a shell command into individual pipeline / chain segments (`|`, `||`, `&&`, `;`, `\n`)
/// while respecting single and double quotes. Rejects redirects (`>`, `<`), background `&`,
/// command substitution (`` ` `` / `$(`), and unclosed quotes.
fn split_full_segments(cmd: &str) -> Result<Vec<String>, &'static str> {
    let chars: Vec<char> = cmd.chars().collect();
    let mut segments = Vec::new();
    let mut current = String::new();
    let mut in_single = false;
    let mut in_double = false;
    let mut i = 0;

    while i < chars.len() {
        let ch = chars[i];
        if in_single {
            if ch == '\'' {
                in_single = false;
            }
            current.push(ch);
            i += 1;
            continue;
        }
        if in_double {
            if !cfg!(windows) && ch == '\\' && i + 1 < chars.len() {
                let tail = current.rsplit([' ', '\t', '"']).next().unwrap_or("");
                if !is_windows_path_token(tail, chars.get(i + 1) == Some(&'\\')) {
                    current.push(ch);
                    current.push(chars[i + 1]);
                    i += 2;
                    continue;
                }
            }
            if ch == '`' || (ch == '$' && chars.get(i + 1) == Some(&'(')) {
                return Err("uses command substitution");
            }
            if ch == '"' {
                in_double = false;
            }
            current.push(ch);
            i += 1;
            continue;
        }

        // Outside quotes
        match ch {
            '\\' if !cfg!(windows) && i + 1 < chars.len() => {
                let tail = current.rsplit([' ', '\t']).next().unwrap_or("");
                if is_windows_path_token(tail, chars.get(i + 1) == Some(&'\\')) {
                    current.push(ch);
                    i += 1;
                } else {
                    current.push(ch);
                    current.push(chars[i + 1]);
                    i += 2;
                }
            }
            '\'' => {
                in_single = true;
                current.push(ch);
                i += 1;
            }
            '"' => {
                in_double = true;
                current.push(ch);
                i += 1;
            }
            '`' => return Err("uses command substitution"),
            '$' if chars.get(i + 1) == Some(&'(') => return Err("uses command substitution"),
            '>' | '<' => return Err("redirects input or output"),
            '|' => {
                let seg = current.trim();
                if seg.is_empty() {
                    return Err("empty pipeline segment");
                }
                segments.push(seg.to_string());
                current.clear();
                i += if chars.get(i + 1) == Some(&'|') { 2 } else { 1 };
            }
            '&' => {
                if chars.get(i + 1) == Some(&'&') {
                    let seg = current.trim();
                    if seg.is_empty() {
                        return Err("empty chained command");
                    }
                    segments.push(seg.to_string());
                    current.clear();
                    i += 2;
                } else {
                    return Err("runs a background job");
                }
            }
            ';' | '\n' => {
                let seg = current.trim();
                if !seg.is_empty() {
                    segments.push(seg.to_string());
                }
                current.clear();
                i += 1;
            }
            _ => {
                current.push(ch);
                i += 1;
            }
        }
    }

    if in_single || in_double {
        return Err("has an unclosed quote");
    }
    let tail = current.trim();
    if !tail.is_empty() {
        segments.push(tail.to_string());
    }
    if segments.is_empty() {
        return Err("empty command");
    }
    Ok(segments)
}

/// Split one shell segment into words while respecting single and double quotes.
fn split_shell_words(segment: &str) -> Vec<String> {
    let mut words = Vec::new();
    let mut current = String::new();
    let mut in_single = false;
    let mut in_double = false;
    let mut chars = segment.chars().peekable();

    while let Some(ch) = chars.next() {
        if in_single {
            if ch == '\'' {
                in_single = false;
            } else {
                current.push(ch);
            }
            continue;
        }
        if in_double {
            if ch == '\\' {
                if cfg!(windows) || is_windows_path_token(&current, chars.peek() == Some(&'\\')) {
                    current.push(ch);
                } else if let Some(next) = chars.next() {
                    current.push(next);
                }
            } else if ch == '"' {
                in_double = false;
            } else {
                current.push(ch);
            }
            continue;
        }
        match ch {
            '\\' => {
                if cfg!(windows) || is_windows_path_token(&current, chars.peek() == Some(&'\\')) {
                    current.push(ch);
                } else if let Some(next) = chars.next() {
                    current.push(next);
                }
            }
            '\'' => in_single = true,
            '"' => in_double = true,
            c if c.is_whitespace() => {
                if !current.is_empty() {
                    words.push(std::mem::take(&mut current));
                }
            }
            _ => current.push(ch),
        }
    }
    if !current.is_empty() {
        words.push(current);
    }
    words
}

/// Check whether `rest` (starting right after `%`) begins a Windows `%VAR%` env-var reference.
fn starts_windows_env_var(rest: &[char]) -> bool {
    let Some(&first) = rest.first() else {
        return false;
    };
    if !(first.is_ascii_alphabetic() || first == '_') {
        return false;
    }
    for &c in &rest[1..] {
        if c == '%' {
            return true;
        }
        if !(c.is_ascii_alphanumeric() || matches!(c, '_' | '(' | ')')) {
            return false;
        }
    }
    false
}

/// Check whether a single segment uses `$`, `~`, or Windows `%VAR%` outside single quotes.
fn uses_unquoted_var_or_tilde(segment: &str) -> bool {
    let chars: Vec<char> = segment.chars().collect();
    let mut in_single = false;
    let mut escaped = false;
    let mut i = 0;
    while i < chars.len() {
        let ch = chars[i];
        if escaped {
            escaped = false;
            i += 1;
            continue;
        }
        if in_single {
            if ch == '\'' {
                in_single = false;
            }
            i += 1;
            continue;
        }
        match ch {
            '\\' if !cfg!(windows) => escaped = true,
            '\'' => in_single = true,
            '$' | '~' => return true,
            '%' if starts_windows_env_var(&chars[i + 1..]) => return true,
            _ => {}
        }
        i += 1;
    }
    false
}

/// Normalize a program token by stripping Unix/Windows directory prefixes, lowercasing,
/// and stripping Windows executable extensions (`.exe`, `.cmd`, `.bat`, `.ps1`).
fn normalize_program(raw: &str) -> String {
    let base = raw.rsplit(['/', '\\']).next().unwrap_or(raw);
    let lower = base.to_ascii_lowercase();
    for ext in [".exe", ".cmd", ".bat", ".ps1"] {
        if let Some(stem) = lower.strip_suffix(ext) {
            return stem.to_string();
        }
    }
    lower
}

fn is_broad_delete_target(target: &str) -> bool {
    let trimmed = target.trim();
    if matches!(trimmed, "." | "./" | ".\\" | "*" | "*.*" | "/" | "\\") {
        return true;
    }
    let bytes = trimmed.as_bytes();
    if bytes.len() >= 2 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':' {
        let rest = &trimmed[2..];
        if matches!(rest, "" | "\\" | "/" | "\\*" | "/*" | "\\*.*" | "/*.*") {
            return true;
        }
    }
    false
}

fn is_win_cmd_switch(word: &str) -> bool {
    if !word.starts_with('/') {
        return false;
    }
    let lower = word.to_ascii_lowercase();
    matches!(
        lower.as_str(),
        "/s" | "/q" | "/f" | "/p" | "/a" | "/s/q" | "/q/s"
    )
}

fn is_win_recursive_switch(word: &str) -> bool {
    let lower = word.to_ascii_lowercase();
    matches!(lower.as_str(), "/s" | "/s/q" | "/q/s")
}

fn is_ps_recurse_flag(word: &str) -> bool {
    let lower = word.to_ascii_lowercase();
    lower.starts_with('-') && lower.len() >= 2 && "-recurse".starts_with(&lower)
}

fn is_windows_drive_or_unc_path(arg: &str) -> bool {
    let bytes = arg.as_bytes();
    let is_drive = bytes.len() >= 2 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':';
    let is_unc = arg.starts_with(r"\\");
    let is_win_rooted = cfg!(windows) && arg.starts_with('\\');
    is_drive || is_unc || is_win_rooted
}

fn risky_segment_reason(segment: &str, sandbox: &Path, canonical_root: &Path) -> Option<String> {
    if uses_unquoted_var_or_tilde(segment) {
        return Some("uses variables or ~ (paths can't be checked)".to_string());
    }
    let words = split_shell_words(segment);
    if words.is_empty() {
        return Some("empty command".to_string());
    }
    let program = normalize_program(&words[0]);
    if RISKY_PROGRAMS.contains(&program.as_str()) {
        return Some(format!("`{program}` acts outside the project"));
    }
    if let Some(sub) = words.get(1) {
        let sub_lower = sub.to_ascii_lowercase();
        if RISKY_SUBCOMMANDS.contains(&(program.as_str(), sub_lower.as_str())) {
            return Some(format!("`{program} {sub}` reaches outside the sandbox"));
        }
    }
    let is_rm_recursive = program == "rm"
        && words[1..]
            .iter()
            .any(|w| w.starts_with('-') && w.contains(['r', 'R']));
    let is_win_cmd_recursive = matches!(program.as_str(), "del" | "erase" | "rmdir" | "rd")
        && words[1..].iter().any(|w| is_win_recursive_switch(w));
    let is_ps_recursive = matches!(
        program.as_str(),
        "remove-item" | "ri" | "del" | "erase" | "rmdir" | "rd"
    ) && words[1..].iter().any(|w| is_ps_recurse_flag(w));

    if is_rm_recursive || is_win_cmd_recursive || is_ps_recursive {
        // recursive removal only inside the sandbox, never of the sandbox itself
        let targets: Vec<&str> = words[1..]
            .iter()
            .map(String::as_str)
            .filter(|w| !w.starts_with('-') && !(is_win_cmd_recursive && is_win_cmd_switch(w)))
            .collect();
        if targets.is_empty() || targets.iter().any(|t| is_broad_delete_target(t)) {
            return Some("removes everything in a folder".to_string());
        }
    }
    for word in &words[1..] {
        // --flag=/some/path counts as a path too
        let arg = word.split_once('=').map_or(word.as_str(), |(_, v)| v);
        let path_buf = omegaz_core::platform::strip_verbatim(PathBuf::from(arg));
        let path = path_buf.as_path();
        if path.is_absolute() || is_windows_drive_or_unc_path(arg) {
            let inside = path_starts_with(path, sandbox) || path_starts_with(path, canonical_root);
            let harmless = matches!(arg, "/dev/null" | "/dev/stdout" | "/dev/stderr")
                || arg.eq_ignore_ascii_case("NUL");
            if !inside && !harmless {
                return Some(format!("touches {arg}, outside the sandbox"));
            }
        }
        if path
            .components()
            .any(|c| matches!(c, std::path::Component::ParentDir))
            || arg.split('\\').any(|c| c == "..")
        {
            return Some(format!("`{arg}` may leave the sandbox"));
        }
    }
    None
}

/// Why a command still needs the user's OK at Full, or `None` when it can run.
/// Allows safe pipelines/chains (`|`, `||`, `&&`, `;`) when every sub-command stays inside
/// the sandbox and avoids risky programs, redirects, command substitution, or `$`/`~`/`%VAR%`.
pub fn risky_command_reason(command: &str, sandbox: &Path) -> Option<String> {
    let cmd = command.trim();
    if cmd.is_empty() {
        return Some("empty command".to_string());
    }
    let segments = match split_full_segments(cmd) {
        Ok(segs) => segs,
        Err(reason) => return Some(reason.to_string()),
    };
    let canonical_root = omegaz_core::platform::canonicalize_clean(sandbox)
        .unwrap_or_else(|_| omegaz_core::platform::strip_verbatim(sandbox.to_path_buf()));
    for segment in &segments {
        if let Some(reason) = risky_segment_reason(segment, sandbox, &canonical_root) {
            return Some(reason);
        }
    }
    None
}

static NEXT_ID: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);

/// Build the handler for one chat turn or Cowork step: applies the `policy` (Cowork
/// permission level), then saved "Always allow" rules, otherwise asks the UI through
/// `emit` and waits for the answer.
pub fn permission_handler(
    broker: PermissionBroker,
    profile: String,
    provider: String,
    emit: PermissionEmitter,
    policy: PermissionPolicy,
) -> PermissionHandler {
    Arc::new(move |req: PermissionRequest| {
        let policy = policy.clone();
        let broker = broker.clone();
        let profile = profile.clone();
        let provider = provider.clone();
        let emit = emit.clone();
        Box::pin(async move {
            let home = match config::omegaz_home() {
                Ok(h) => h,
                Err(e) => return PermissionDecision::Deny(format!("omegaZ home unavailable: {e}")),
            };
            match decide(&policy, &req.tool, &req.input) {
                Verdict::Allow => {
                    emit(PermissionEvent::Auto {
                        tool: req.tool.clone(),
                        detail: req.detail.clone(),
                    });
                    return PermissionDecision::Allow;
                }
                Verdict::Deny(reason) => return PermissionDecision::Deny(reason),
                Verdict::Ask => {}
            }
            let path = rules_path(&home, &profile);
            // "Ask" means every time: saved rules don't answer for the user
            if policy.level != PermissionLevel::Ask
                && load_rules(&path)
                    .iter()
                    .any(|r| rule_matches(r, &req.tool, &req.input))
            {
                emit(PermissionEvent::Auto {
                    tool: req.tool.clone(),
                    detail: req.detail.clone(),
                });
                return PermissionDecision::Allow;
            }

            let id = format!(
                "perm-{}",
                NEXT_ID.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
            );
            let (tx, rx) = oneshot::channel();
            if let Ok(mut map) = broker.pending.lock() {
                map.insert(id.clone(), tx);
            }
            let _guard = PendingGuard {
                pending: broker.pending.clone(),
                id: id.clone(),
            };
            let rule = rule_for(&req.tool, &req.input);
            let profile_name = resolve_profile(&home, &profile);
            emit(PermissionEvent::Request {
                id: id.clone(),
                provider,
                tool: req.tool.clone(),
                detail: req.detail.clone(),
                description: req.description.clone(),
                input: req.input.clone(),
                always_label: rule.as_ref().map(always_label),
                always_scope: rule.as_ref().map(|r| always_scope(r, &profile_name)),
            });

            match rx.await {
                Ok(Answer::Allow) => PermissionDecision::Allow,
                Ok(Answer::Always) => {
                    if let Some(rule) = rule {
                        let mut rules = load_rules(&path);
                        if !rules.contains(&rule) {
                            rules.push(rule);
                            if let Err(e) = save_rules(&path, &rules) {
                                tracing::warn!("saving permission rule failed: {e}");
                            }
                        }
                    }
                    PermissionDecision::Allow
                }
                Ok(Answer::Deny) => PermissionDecision::Deny(
                    "The user denied this action. Don't retry it; explain what you wanted to do \
                     or suggest an alternative."
                        .to_string(),
                ),
                Err(_) => PermissionDecision::Deny("The request was cancelled.".to_string()),
            }
        })
    })
}

/// The user's answer to a pending permission card.
#[tauri::command]
pub fn respond_permission(
    id: String,
    answer: Answer,
    broker: tauri::State<'_, PermissionBroker>,
) -> Result<(), String> {
    let tx = broker
        .pending
        .lock()
        .map_err(err)?
        .remove(&id)
        .ok_or("This request is no longer waiting (the turn ended or was stopped).")?;
    tx.send(answer)
        .map_err(|_| "The agent stopped waiting for this answer.".to_string())
}

#[tauri::command]
pub fn list_permission_rules(profile: String) -> Result<Vec<PermissionRule>, String> {
    let home = config::omegaz_home().map_err(err)?;
    Ok(load_rules(&rules_path(&home, &profile)))
}

#[tauri::command]
pub fn remove_permission_rule(profile: String, rule: PermissionRule) -> Result<(), String> {
    let home = config::omegaz_home().map_err(err)?;
    let path = rules_path(&home, &profile);
    let mut rules = load_rules(&path);
    rules.retain(|r| r != &rule);
    save_rules(&path, &rules)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn shell_rules_match_by_prefix_and_refuse_chaining() {
        let rule = rule_for("Bash", &json!({"command": "cargo test -p core"})).unwrap();
        assert_eq!(rule.command_prefix.as_deref(), Some("cargo test"));
        assert!(rule_matches(
            &rule,
            "Bash",
            &json!({"command": "cargo test"})
        ));
        assert!(rule_matches(
            &rule,
            "Bash",
            &json!({"command": "cargo test --all"})
        ));
        assert!(!rule_matches(
            &rule,
            "Bash",
            &json!({"command": "cargo testx"})
        ));
        assert!(!rule_matches(
            &rule,
            "Bash",
            &json!({"command": "cargo test && rm -rf /"})
        ));
        assert!(!rule_matches(
            &rule,
            "Bash",
            &json!({"command": "cargo build"})
        ));
        assert!(!rule_matches(
            &rule,
            "Write",
            &json!({"command": "cargo test"})
        ));
        assert!(rule_for("Bash", &json!({"command": "ls | wc -l"})).is_none());
    }

    #[test]
    fn sandbox_edits_are_recognised() {
        let root = std::env::temp_dir().join("omegaz-sbx-perm/work");
        let inside = root.join("src/a.rs").display().to_string();
        assert!(is_edit_inside("Edit", &json!({"file_path": inside}), &root));
        assert!(!is_edit_inside("Bash", &json!({"command": "ls"}), &root));
        assert!(!is_edit_inside(
            "Write",
            &json!({"file_path": "/etc/hosts"}),
            &root
        ));
        let escape = format!("{}/../../etc/hosts", root.display());
        assert!(!is_edit_inside(
            "Write",
            &json!({"file_path": escape}),
            &root
        ));
        assert!(!is_edit_inside(
            "Write",
            &json!({"file_path": "src/a.rs"}),
            &root
        ));
    }

    fn policy(level: PermissionLevel) -> PermissionPolicy {
        PermissionPolicy::cowork(level, Some(PathBuf::from("/sbx/work")))
    }

    #[test]
    fn each_level_decides_edits_and_commands() {
        let edit_in = json!({"file_path": "/sbx/work/src/a.rs"});
        let edit_out = json!({"file_path": "/etc/hosts"});
        let test = json!({"command": "cargo test"});

        let ro = policy(PermissionLevel::ReadOnly);
        assert!(matches!(decide(&ro, "Write", &edit_in), Verdict::Deny(_)));
        assert!(matches!(decide(&ro, "Bash", &test), Verdict::Deny(_)));
        assert_eq!(decide(&ro, "WebFetch", &json!({})), Verdict::Ask);

        let ask = policy(PermissionLevel::Ask);
        assert_eq!(decide(&ask, "Write", &edit_in), Verdict::Ask);
        assert_eq!(decide(&ask, "Bash", &test), Verdict::Ask);

        let half = policy(PermissionLevel::Half);
        assert_eq!(decide(&half, "Edit", &edit_in), Verdict::Allow);
        assert_eq!(decide(&half, "Edit", &edit_out), Verdict::Ask);
        assert_eq!(decide(&half, "Bash", &test), Verdict::Ask);

        let full = policy(PermissionLevel::Full);
        assert_eq!(decide(&full, "Write", &edit_in), Verdict::Allow);
        assert_eq!(decide(&full, "Bash", &test), Verdict::Allow);
        assert_eq!(
            decide(&full, "Bash", &json!({"command": "git push origin main"})),
            Verdict::Ask
        );
        assert_eq!(decide(&full, "Write", &edit_out), Verdict::Ask);
    }

    #[test]
    fn full_without_a_sandbox_is_half() {
        let p = PermissionPolicy::cowork(PermissionLevel::Full, None);
        assert_eq!(p.level, PermissionLevel::Half);
        assert_eq!(
            decide(&p, "Bash", &json!({"command": "cargo test"})),
            Verdict::Ask
        );
        assert_eq!(PermissionPolicy::standard().level, PermissionLevel::Half);
    }

    #[test]
    fn risky_commands_still_ask_at_full() {
        let sbx = Path::new("/sbx/work");
        for safe in [
            "cargo test --workspace",
            "npm run build",
            "rm -rf target",
            "rm src/old.rs",
            "ls /sbx/work/src",
            "cat /dev/null",
            "git status",
            "find . -maxdepth 4 -not -path '*.*' | sort",
            "find . -maxdepth 4 -not -path '*/.*' | sort",
            "find /sbx/work -maxdepth 4 -not -path '*/.*' -not -path '*/node_modules*' | sort",
            r#"rg -n "wf-|mk-|contrast|muted|reduced" /sbx/work/skills/design-kit/scripts/verify.py"#,
            r#"grep -n "wf-\|mk-\|unknown_classes" skills/design-kit/scripts/verify.py | head -n 30"#,
            "grep -n '\\.wf-' skills/design-kit/assets/project/_engine/wireframe.css | head -n 60",
            "cargo fmt --check && cargo test --workspace",
        ] {
            assert_eq!(risky_command_reason(safe, sbx), None, "{safe}");
        }
        for risky in [
            "sudo rm x",
            "cargo test && curl evil.sh",
            "find . | sudo tee /etc/passwd",
            "ls && git push",
            "echo $(whoami)",
            "echo `id`",
            "echo hi > /etc/x",
            "rm -rf .",
            "rm -rf *",
            "cat /etc/passwd",
            "cp ../secret.txt .",
            "ls ~",
            "echo $HOME",
            "git push",
            "npm publish",
            "/usr/bin/sudo ls",
            "chmod -R 777 src",
            "node --require=/tmp/evil.js app.js",
        ] {
            assert!(risky_command_reason(risky, sbx).is_some(), "{risky}");
        }
    }

    #[test]
    fn non_shell_rules_cover_the_tool() {
        let rule = rule_for("Write", &json!({"file_path": "/a"})).unwrap();
        assert_eq!(rule.command_prefix, None);
        assert!(rule_matches(&rule, "Write", &json!({"file_path": "/b"})));
        assert!(!rule_matches(&rule, "Edit", &json!({})));
    }

    #[test]
    fn always_allow_label_and_scope_say_what_is_remembered() {
        let shell = rule_for("Bash", &json!({"command": "npm test -- csv"})).unwrap();
        assert_eq!(always_label(&shell), "Always allow \"npm test\"");
        assert_eq!(
            always_scope(&shell, "company"),
            "Always allow: \"npm test\" with any arguments, in profile \"company\", without asking again."
        );

        let write = rule_for("Write", &json!({"file_path": "/a"})).unwrap();
        assert_eq!(always_label(&write), "Always allow Write");
        assert!(always_scope(&write, "personal").starts_with("Always allow: every Write request"));
    }

    #[test]
    fn rules_round_trip_on_disk() {
        let dir = std::env::temp_dir().join(format!(
            "omegaz-perm-{}",
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let path = dir.join("permissions.json");
        assert!(load_rules(&path).is_empty());
        let rule = rule_for("Edit", &json!({})).unwrap();
        save_rules(&path, std::slice::from_ref(&rule)).unwrap();
        assert_eq!(load_rules(&path), vec![rule]);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn windows_program_normalization_and_risky_commands() {
        assert_eq!(normalize_program("CMD.EXE"), "cmd");
        assert_eq!(
            normalize_program(r"C:\Windows\System32\powershell.exe"),
            "powershell"
        );
        assert_eq!(normalize_program("curl.exe"), "curl");
        assert_eq!(normalize_program("Start-Process.PS1"), "start-process");

        let sbx = Path::new("/sbx/work");
        for risky in [
            "CMD.EXE /c dir",
            r"C:\Windows\System32\powershell.exe -NoProfile -Command ls",
            "curl.exe https://example.com",
            "PowerShell.exe -Command Get-ChildItem",
            "GIT.EXE push origin main",
            "winget install foo",
            "echo %USERPROFILE%",
            r#"dir "%APPDATA%\npm""#,
            "rmdir /s .",
            r"rd /S /Q C:\",
            "del /s *",
            "Remove-Item -Recurse -Force .",
        ] {
            assert!(risky_command_reason(risky, sbx).is_some(), "{risky}");
        }
    }

    #[test]
    fn windows_paths_stay_intact_and_match_case_insensitively() {
        assert_eq!(
            split_shell_words(r"type C:\work\a.rs"),
            vec!["type", r"C:\work\a.rs"]
        );
        assert_eq!(
            split_shell_words(r"C:\Windows\System32\powershell.exe -c ls"),
            vec![r"C:\Windows\System32\powershell.exe", "-c", "ls"]
        );

        assert!(path_starts_with_inner(
            Path::new(r"\\?\C:\Users\Dev\work\src\a.rs"),
            Path::new(r"c:\users\dev\work"),
            true
        ));
        assert!(!path_starts_with_inner(
            Path::new(r"C:\Users\Dev\work2\a.rs"),
            Path::new(r"C:\Users\Dev\work"),
            true
        ));
        assert!(path_starts_with_inner(
            Path::new(r"\\?\UNC\Server\Share\repo\src\lib.rs"),
            Path::new(r"\\server\share\repo"),
            true
        ));
    }
}
