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
    let target = Path::new(raw);
    if !target.is_absolute()
        || target
            .components()
            .any(|c| matches!(c, std::path::Component::ParentDir))
    {
        return false;
    }
    let canonical_root = root.canonicalize().unwrap_or_else(|_| root.to_path_buf());
    target.starts_with(root) || target.starts_with(&canonical_root)
}

static NEXT_ID: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);

/// Build the handler for one chat turn or Cowork step: auto-allows saved rules,
/// otherwise asks the UI through `emit` and waits for the answer.
pub fn permission_handler(
    broker: PermissionBroker,
    profile: String,
    provider: String,
    emit: PermissionEmitter,
    // file edits under this folder are allowed without asking (a Cowork sandbox)
    auto_allow_edits_under: Option<PathBuf>,
) -> PermissionHandler {
    Arc::new(move |req: PermissionRequest| {
        let sandbox = auto_allow_edits_under.clone();
        let broker = broker.clone();
        let profile = profile.clone();
        let provider = provider.clone();
        let emit = emit.clone();
        Box::pin(async move {
            let home = match config::omegaz_home() {
                Ok(h) => h,
                Err(e) => return PermissionDecision::Deny(format!("omegaZ home unavailable: {e}")),
            };
            if let Some(root) = &sandbox
                && is_edit_inside(&req.tool, &req.input, root)
            {
                emit(PermissionEvent::Auto {
                    tool: req.tool.clone(),
                    detail: req.detail.clone(),
                });
                return PermissionDecision::Allow;
            }
            let path = rules_path(&home, &profile);
            if load_rules(&path)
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
}
