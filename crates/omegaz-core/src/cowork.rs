use std::collections::HashSet;
use std::fs;
use std::path::Path;

use anyhow::{Context, Result};
use rusqlite::{Connection, OptionalExtension, params};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::attachments::AttachmentDto;

pub mod files;
pub mod sandbox;
pub mod verify;

const MAX_PLAN_STEPS: usize = 12;
const BRIEF_OUTPUT_MAX_CHARS: usize = 400;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CoworkAutonomy {
    AskEveryStep,
    Sandbox,
    Trusted,
}

/// What the agent may do in a Cowork task without asking. Independent of the pacing
/// (`CoworkAutonomy`: run all steps or step by step).
///
/// | level     | edit files in the sandbox | run commands                         |
/// |-----------|---------------------------|--------------------------------------|
/// | ReadOnly  | refused                   | refused                              |
/// | Ask       | asks every time           | asks every time (saved rules ignored)|
/// | Half      | allowed                   | asks, unless an "Always allow" rule  |
/// | Full      | allowed                   | allowed, except risky commands       |
///
/// Full needs a sandbox: without one the task runs as Half.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PermissionLevel {
    ReadOnly,
    Ask,
    #[default]
    Half,
    Full,
}

impl PermissionLevel {
    /// What actually applies: Full is only honoured with a sandbox copy to work in.
    pub fn effective(self, has_sandbox: bool) -> Self {
        match self {
            PermissionLevel::Full if !has_sandbox => PermissionLevel::Half,
            other => other,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TaskStatus {
    Planning,
    AwaitingPlanApproval,
    Running,
    Paused,
    NeedsApproval,
    Review,
    Done,
    Failed,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum StepStatus {
    Pending,
    Running,
    NeedsApproval,
    Done,
    Failed,
    Skipped,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CoworkStep {
    pub id: String,
    pub title: String,
    pub status: StepStatus,
    pub output: String,
    #[serde(default)]
    pub actions: Vec<String>,
    pub started_at: Option<i64>,
    pub finished_at: Option<i64>,
    /// Extra instructions for this step only, e.g. the error summary of a verification fix.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub detail: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CoworkTask {
    pub id: String,
    pub profile: String,
    pub goal: String,
    pub workspace: String,
    #[serde(default)]
    pub constraints: String,
    /// Files/images attached when the task was created (metadata only; bytes live in the
    /// profile attachment folder and are copied into the sandbox for execution).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub attachments: Vec<AttachmentDto>,
    pub provider: String,
    pub model: String,
    pub autonomy: CoworkAutonomy,
    /// Older tasks have none: Half, which is how every task behaved before.
    #[serde(default)]
    pub permission_level: PermissionLevel,
    pub status: TaskStatus,
    pub plan: Vec<CoworkStep>,
    #[serde(default)]
    pub steering: Vec<String>,
    pub summary: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub effort: Option<String>,
    /// Work directly in the workspace instead of a sandbox copy.
    #[serde(default)]
    pub sandbox_disabled: bool,
    /// The sandbox copy, once the first step has run.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sandbox: Option<sandbox::SandboxInfo>,
    /// What the user did with each sandbox change, newest last.
    #[serde(default)]
    pub review_log: Vec<ReviewEntry>,
    /// Sandbox files the user changed in the Files tab (Review labels them "edited by you").
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub user_edited: Vec<String>,
    /// The verification gate's latest result (checks run after the last step).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub verification: Option<verify::VerificationState>,
    pub created_at: i64,
    pub updated_at: i64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ReviewAction {
    Accepted,
    /// accepted by replacing a real file that had changed meanwhile
    Overwritten,
    Rejected,
    /// some hunks of the file applied; the rest stays in review
    PartiallyAccepted,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReviewEntry {
    pub path: String,
    pub action: ReviewAction,
    pub at: i64,
}

pub struct CoworkStore {
    conn: Connection,
}

impl CoworkStore {
    pub fn open(db_path: &Path) -> Result<Self> {
        if let Some(parent) = db_path.parent()
            && !parent.as_os_str().is_empty()
        {
            fs::create_dir_all(parent)
                .with_context(|| format!("failed to create directory {}", parent.display()))?;
        }

        let conn = Connection::open(db_path)
            .with_context(|| format!("failed to open cowork db at {}", db_path.display()))?;

        conn.execute_batch(
            "CREATE TABLE IF NOT EXISTS cowork_tasks (
                id TEXT PRIMARY KEY,
                profile TEXT NOT NULL,
                updated_at INTEGER NOT NULL,
                payload_json TEXT NOT NULL
            );
            CREATE INDEX IF NOT EXISTS idx_cowork_tasks_profile_updated
                ON cowork_tasks(profile, updated_at DESC);",
        )
        .context("failed to initialize cowork tables")?;

        Ok(Self { conn })
    }

    pub fn upsert_task(&self, task: &CoworkTask) -> Result<()> {
        let payload_json = serde_json::to_string(task)
            .with_context(|| format!("failed to serialize cowork task '{}'", task.id))?;
        self.conn
            .execute(
                "INSERT INTO cowork_tasks (id, profile, updated_at, payload_json)
                 VALUES (?1, ?2, ?3, ?4)
                 ON CONFLICT(id) DO UPDATE SET
                     profile = excluded.profile,
                     updated_at = excluded.updated_at,
                     payload_json = excluded.payload_json",
                params![task.id, task.profile, task.updated_at, payload_json],
            )
            .with_context(|| format!("failed to upsert cowork task '{}'", task.id))?;
        Ok(())
    }

    pub fn get_task(&self, id: &str) -> Result<Option<CoworkTask>> {
        let payload: Option<String> = self
            .conn
            .query_row(
                "SELECT payload_json FROM cowork_tasks WHERE id = ?1",
                params![id],
                |row| row.get(0),
            )
            .optional()
            .with_context(|| format!("failed to query cowork task '{id}'"))?;

        match payload {
            Some(json) => {
                let task = serde_json::from_str(&json)
                    .with_context(|| format!("failed to deserialize cowork task '{id}'"))?;
                Ok(Some(task))
            }
            None => Ok(None),
        }
    }

    pub fn list_tasks(&self, profile: &str) -> Result<Vec<CoworkTask>> {
        let mut stmt = self
            .conn
            .prepare(
                "SELECT payload_json FROM cowork_tasks
                 WHERE profile = ?1
                 ORDER BY updated_at DESC, rowid DESC",
            )
            .context("failed to prepare list_tasks query")?;

        let rows = stmt
            .query_map(params![profile], |row| row.get::<_, String>(0))
            .with_context(|| format!("failed to list cowork tasks for profile '{profile}'"))?;

        let mut tasks = Vec::new();
        for row in rows {
            let json = row.context("failed to read cowork task row")?;
            let task: CoworkTask = serde_json::from_str(&json)
                .context("failed to deserialize cowork task from list_tasks")?;
            tasks.push(task);
        }
        Ok(tasks)
    }

    pub fn delete_task(&self, id: &str) -> Result<bool> {
        let deleted = self
            .conn
            .execute("DELETE FROM cowork_tasks WHERE id = ?1", params![id])
            .with_context(|| format!("failed to delete cowork task '{id}'"))?;
        Ok(deleted > 0)
    }
}

pub fn build_plan_prompt(goal: &str, workspace: &str, constraints: &str) -> String {
    build_plan_prompt_with_attachments(goal, workspace, constraints, &[])
}

pub fn build_plan_prompt_with_attachments(
    goal: &str,
    workspace: &str,
    constraints: &str,
    attachments: &[AttachmentDto],
) -> String {
    let constraints_text = if constraints.trim().is_empty() {
        "None"
    } else {
        constraints.trim()
    };
    let attachments_text = format_task_attachments(attachments);

    format!(
        "You are planning a cowork task.\n\
         \n\
         Goal:\n\
         {goal}\n\
         \n\
         Workspace:\n\
         {workspace}\n\
         \n\
         Constraints:\n\
         {constraints_text}{attachments_text}\n\
         \n\
         Break this task into 3 to 7 concrete, actionable steps in execution order.\n\
         Return ONLY a JSON array of step titles, with no extra commentary or markdown:\n\
         [\"Step 1...\", \"Step 2...\"]",
        goal = goal.trim(),
        workspace = workspace.trim(),
    )
}

fn format_task_attachments(attachments: &[AttachmentDto]) -> String {
    if attachments.is_empty() {
        return String::new();
    }
    let mut out = String::from("\n\nAttached files/images (read them when relevant):\n");
    for att in attachments {
        out.push_str(&format!("- {} ({}) — {}\n", att.name, att.kind, att.path));
    }
    out
}

pub fn parse_plan_steps(raw: &str) -> Vec<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Vec::new();
    }

    // 1. Try direct JSON or fenced JSON blocks first.
    if let Some(steps) = try_parse_json_steps(trimmed) {
        return normalize_steps(steps);
    }

    for block in extract_fenced_blocks(trimmed) {
        if let Some(steps) = try_parse_json_steps(block) {
            return normalize_steps(steps);
        }
    }

    // 2. Try extracting an embedded JSON array or object from surrounding text.
    if let Some(steps) = try_extract_embedded_json(trimmed) {
        return normalize_steps(steps);
    }

    // 3. Fallback: parse markdown numbered or bulleted lines.
    let mut parsed = Vec::new();
    for line in trimmed.lines() {
        let line = line.trim();
        if line.is_empty() || line.starts_with("```") {
            continue;
        }
        if let Some(item) = strip_list_marker(line) {
            parsed.push(item.to_string());
        }
    }

    normalize_steps(parsed)
}

pub fn build_step_prompt(task: &CoworkTask, step_index: usize) -> String {
    let mut out = String::new();
    out.push_str("You are executing a step of a cowork task.\n\n");
    out.push_str(&format!("Goal:\n{}\n\n", task.goal.trim()));
    out.push_str(&format!("Workspace:\n{}\n\n", task.workspace.trim()));

    if !task.constraints.trim().is_empty() {
        out.push_str(&format!("Constraints:\n{}\n\n", task.constraints.trim()));
    }
    if !task.attachments.is_empty() {
        out.push_str(&format_task_attachments(&task.attachments));
        out.push('\n');
    }

    let completed: Vec<(usize, &CoworkStep)> = task
        .plan
        .iter()
        .enumerate()
        .filter(|(idx, step)| *idx < step_index || step.status == StepStatus::Done)
        .filter(|(idx, _)| *idx != step_index)
        .collect();

    if !completed.is_empty() {
        out.push_str("Completed Steps:\n");
        for (idx, step) in completed {
            out.push_str(&format!("{}. {} ({:?})", idx + 1, step.title, step.status));
            let brief = brief_excerpt(&step.output, BRIEF_OUTPUT_MAX_CHARS);
            if !brief.is_empty() {
                out.push_str(&format!("\n   Output: {brief}"));
            }
            out.push('\n');
        }
        out.push('\n');
    }

    if let Some(step) = task.plan.get(step_index) {
        out.push_str(&format!(
            "Current Step ({}/{}):\n{}\n\n",
            step_index + 1,
            task.plan.len(),
            step.title.trim()
        ));
        if let Some(detail) = step.detail.as_deref().filter(|d| !d.trim().is_empty()) {
            out.push_str(&format!("Details for this step:\n{}\n\n", detail.trim()));
        }
    } else {
        out.push_str(&format!(
            "Current Step ({}/{}):\n(step index out of range)\n\n",
            step_index + 1,
            task.plan.len()
        ));
    }

    if !task.steering.is_empty() {
        out.push_str("Steering Instructions (follow all of these):\n");
        for (idx, instruction) in task.steering.iter().enumerate() {
            let text = instruction.trim();
            if !text.is_empty() {
                out.push_str(&format!("{}. {}\n", idx + 1, text));
            }
        }
        out.push('\n');
    }

    out.push_str(
        "Complete the current step within the workspace and report concisely what you did and any key findings or artifacts.",
    );
    out
}

pub fn build_summary_prompt(task: &CoworkTask) -> String {
    let mut out = String::new();
    out.push_str("Summarize the completed cowork task into a clear, concise final report.\n\n");
    out.push_str(&format!("Goal:\n{}\n\n", task.goal.trim()));
    out.push_str(&format!("Workspace:\n{}\n\n", task.workspace.trim()));

    if !task.constraints.trim().is_empty() {
        out.push_str(&format!("Constraints:\n{}\n\n", task.constraints.trim()));
    }
    if !task.attachments.is_empty() {
        out.push_str(&format_task_attachments(&task.attachments));
        out.push('\n');
    }

    if !task.steering.is_empty() {
        out.push_str("Steering Instructions:\n");
        for (idx, instruction) in task.steering.iter().enumerate() {
            let text = instruction.trim();
            if !text.is_empty() {
                out.push_str(&format!("{}. {}\n", idx + 1, text));
            }
        }
        out.push('\n');
    }

    out.push_str("Steps:\n");
    for (idx, step) in task.plan.iter().enumerate() {
        out.push_str(&format!(
            "{}. {} [{:?}]\n",
            idx + 1,
            step.title.trim(),
            step.status
        ));
        let brief = brief_excerpt(&step.output, BRIEF_OUTPUT_MAX_CHARS);
        if !brief.is_empty() {
            out.push_str(&format!("   Output: {brief}\n"));
        }
        if !step.actions.is_empty() {
            out.push_str(&format!("   Actions: {}\n", step.actions.join(", ")));
        }
    }

    out.push_str(
        "\nProvide a concise summary covering what was accomplished, key changes or outputs, and any remaining issues or follow-ups.",
    );
    out
}

fn try_parse_json_steps(candidate: &str) -> Option<Vec<String>> {
    let value: Value = serde_json::from_str(candidate.trim()).ok()?;
    extract_steps_from_json(&value)
}

fn extract_steps_from_json(value: &Value) -> Option<Vec<String>> {
    match value {
        Value::Array(items) => extract_steps_from_array(items),
        Value::Object(map) => {
            let steps_val = map.get("steps")?;
            match steps_val {
                Value::Array(items) => extract_steps_from_array(items),
                _ => None,
            }
        }
        _ => None,
    }
}

fn extract_steps_from_array(items: &[Value]) -> Option<Vec<String>> {
    let mut out = Vec::new();
    for item in items {
        match item {
            Value::String(s) => out.push(s.clone()),
            Value::Object(obj) => {
                if let Some(title) = obj.get("title").and_then(Value::as_str) {
                    out.push(title.to_string());
                }
            }
            _ => {}
        }
    }
    if out.is_empty() { None } else { Some(out) }
}

fn extract_fenced_blocks(input: &str) -> Vec<&str> {
    let mut blocks = Vec::new();
    let mut rest = input;
    while let Some(start_idx) = rest.find("```") {
        let after_open = &rest[start_idx + 3..];
        let Some(newline_idx) = after_open.find('\n') else {
            break;
        };
        let body_start = &after_open[newline_idx + 1..];
        let Some(end_idx) = body_start.find("```") else {
            break;
        };
        blocks.push(&body_start[..end_idx]);
        rest = &body_start[end_idx + 3..];
    }
    blocks
}

fn try_extract_embedded_json(input: &str) -> Option<Vec<String>> {
    for (open, close) in [('[', ']'), ('{', '}')] {
        if let (Some(start), Some(end)) = (input.find(open), input.rfind(close))
            && start < end
            && let Some(steps) = try_parse_json_steps(&input[start..=end])
        {
            return Some(steps);
        }
    }
    None
}

fn strip_list_marker(line: &str) -> Option<&str> {
    let trimmed = line.trim();

    // Bulleted list: "- ", "* ", "• ", "+ ", optionally with markdown checkbox "[ ] " / "[x] "
    for prefix in ["- ", "* ", "• ", "+ "] {
        if let Some(rest) = trimmed.strip_prefix(prefix) {
            return Some(strip_checkbox(rest.trim()));
        }
    }

    // Numbered list: "1. ", "1) ", "1: "
    let bytes = trimmed.as_bytes();
    let mut i = 0;
    while i < bytes.len() && bytes[i].is_ascii_digit() {
        i += 1;
    }
    if i > 0 && i < bytes.len() && matches!(bytes[i], b'.' | b')' | b':') {
        let rest = trimmed[i + 1..].trim();
        if !rest.is_empty() {
            return Some(strip_checkbox(rest));
        }
    }

    None
}

fn strip_checkbox(s: &str) -> &str {
    for prefix in ["[ ] ", "[x] ", "[X] "] {
        if let Some(rest) = s.strip_prefix(prefix) {
            return rest.trim();
        }
    }
    s
}

fn normalize_steps(raw_steps: Vec<String>) -> Vec<String> {
    let mut seen = HashSet::new();
    let mut out = Vec::new();

    for step in raw_steps {
        let cleaned = step.trim().trim_matches('"').trim();
        if cleaned.is_empty() {
            continue;
        }
        let key = cleaned.to_ascii_lowercase();
        if seen.insert(key) {
            out.push(cleaned.to_string());
            if out.len() >= MAX_PLAN_STEPS {
                break;
            }
        }
    }

    out
}

fn brief_excerpt(text: &str, max_chars: usize) -> String {
    let normalized = text
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty())
        .collect::<Vec<_>>()
        .join(" ");
    if normalized.chars().count() <= max_chars {
        return normalized;
    }
    let truncated: String = normalized.chars().take(max_chars).collect();
    format!("{truncated}...")
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;
    use std::time::{SystemTime, UNIX_EPOCH};

    use super::*;

    fn temp_db_path(label: &str) -> PathBuf {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_nanos();
        std::env::temp_dir().join(format!(
            "omegaz_cowork_test_{label}_{}_{nanos}.db",
            std::process::id()
        ))
    }

    fn sample_task(id: &str, profile: &str, updated_at: i64) -> CoworkTask {
        CoworkTask {
            id: id.to_string(),
            profile: profile.to_string(),
            goal: "Refactor authentication module".to_string(),
            workspace: "/tmp/workspace".to_string(),
            constraints: "Do not break existing API".to_string(),
            attachments: Vec::new(),
            provider: "openai".to_string(),
            model: "gpt-4o".to_string(),
            autonomy: CoworkAutonomy::Sandbox,
            permission_level: Default::default(),
            status: TaskStatus::Running,
            plan: vec![
                CoworkStep {
                    id: "step-1".to_string(),
                    title: "Audit existing auth handlers".to_string(),
                    status: StepStatus::Done,
                    output: "Found 3 handlers in src/auth.rs".to_string(),
                    actions: vec!["read src/auth.rs".to_string()],
                    started_at: Some(100),
                    finished_at: Some(110),
                    detail: None,
                },
                CoworkStep {
                    id: "step-2".to_string(),
                    title: "Implement token refresh helper".to_string(),
                    status: StepStatus::Pending,
                    output: String::new(),
                    actions: Vec::new(),
                    started_at: None,
                    finished_at: None,
                    detail: None,
                },
            ],
            steering: vec![
                "Keep functions small and pure".to_string(),
                "Add unit tests for expired tokens".to_string(),
            ],
            summary: None,
            effort: None,
            sandbox_disabled: false,
            sandbox: None,
            review_log: Vec::new(),
            verification: None,
            user_edited: Vec::new(),
            created_at: 100,
            updated_at,
        }
    }

    #[test]
    fn cowork_store_crud_lifecycle() {
        let db_path = temp_db_path("crud");
        let store = CoworkStore::open(&db_path).expect("open cowork store");

        let mut task_a = sample_task("task-a", "default", 200);
        let task_b = sample_task("task-b", "default", 300);
        let task_other = sample_task("task-other", "work", 400);

        store.upsert_task(&task_a).expect("upsert task_a");
        store.upsert_task(&task_b).expect("upsert task_b");
        store.upsert_task(&task_other).expect("upsert task_other");

        let fetched = store
            .get_task("task-a")
            .expect("get task_a")
            .expect("task_a should exist");
        assert_eq!(fetched, task_a);
        assert!(store.get_task("missing").expect("get missing").is_none());

        // List ordered by updated_at DESC and filtered by profile
        let listed = store.list_tasks("default").expect("list default");
        assert_eq!(listed.len(), 2);
        assert_eq!(listed[0].id, "task-b");
        assert_eq!(listed[1].id, "task-a");

        // Update existing task via upsert and confirm ordering changes
        task_a.status = TaskStatus::Done;
        task_a.summary = Some("All done".to_string());
        task_a.updated_at = 500;
        store.upsert_task(&task_a).expect("update task_a");

        let listed_after = store.list_tasks("default").expect("list after update");
        assert_eq!(listed_after[0].id, "task-a");
        assert_eq!(listed_after[0].status, TaskStatus::Done);
        assert_eq!(listed_after[0].summary.as_deref(), Some("All done"));

        // Delete existing and missing
        assert!(store.delete_task("task-b").expect("delete task_b"));
        assert!(!store.delete_task("task-b").expect("delete task_b again"));
        assert!(store.get_task("task-b").expect("get deleted").is_none());
        assert_eq!(store.list_tasks("default").expect("list final").len(), 1);

        let _ = fs::remove_file(&db_path);
    }

    #[test]
    fn parse_plan_steps_handles_json_array() {
        let raw = r#"["Inspect repository", "Implement changes", "Run tests"]"#;
        let steps = parse_plan_steps(raw);
        assert_eq!(
            steps,
            vec!["Inspect repository", "Implement changes", "Run tests"]
        );
    }

    #[test]
    fn parse_plan_steps_handles_fenced_json_and_object() {
        let fenced =
            "Here is the plan:\n```json\n{\"steps\": [\"Step A\", \"Step B\", \"Step A\"]}\n```";
        let steps = parse_plan_steps(fenced);
        assert_eq!(steps, vec!["Step A", "Step B"]);
    }

    #[test]
    fn parse_plan_steps_handles_numbered_and_bulleted_lists_and_caps_at_12() {
        let numbered = "\
1. First step
2. Second step
3) Third step
- Fourth step
* Fifth step
6. First step
";
        let steps = parse_plan_steps(numbered);
        assert_eq!(
            steps,
            vec![
                "First step",
                "Second step",
                "Third step",
                "Fourth step",
                "Fifth step",
            ]
        );

        let many = (1..=15)
            .map(|i| format!("{i}. Step number {i}"))
            .collect::<Vec<_>>()
            .join("\n");
        let capped = parse_plan_steps(&many);
        assert_eq!(capped.len(), 12);
        assert_eq!(capped[0], "Step number 1");
        assert_eq!(capped[11], "Step number 12");
    }

    #[test]
    fn build_step_prompt_includes_context_and_all_steering() {
        let task = sample_task("task-1", "default", 200);
        let prompt = build_step_prompt(&task, 1);

        assert!(prompt.contains("Refactor authentication module"));
        assert!(prompt.contains("/tmp/workspace"));
        assert!(prompt.contains("Do not break existing API"));
        assert!(prompt.contains("Audit existing auth handlers"));
        assert!(prompt.contains("Found 3 handlers in src/auth.rs"));
        assert!(prompt.contains("Implement token refresh helper"));
        assert!(prompt.contains("Keep functions small and pure"));
        assert!(prompt.contains("Add unit tests for expired tokens"));
    }

    #[test]
    fn build_plan_and_summary_prompts_include_core_fields() {
        let plan_prompt = build_plan_prompt("Ship feature X", "/repo", "No breaking changes");
        assert!(plan_prompt.contains("Ship feature X"));
        assert!(plan_prompt.contains("/repo"));
        assert!(plan_prompt.contains("No breaking changes"));
        assert!(plan_prompt.contains("JSON array"));

        let task = sample_task("task-2", "default", 200);
        let summary_prompt = build_summary_prompt(&task);
        assert!(summary_prompt.contains("Refactor authentication module"));
        assert!(summary_prompt.contains("Audit existing auth handlers"));
        assert!(summary_prompt.contains("Implement token refresh helper"));
    }

    #[test]
    fn prompts_include_attachment_paths_and_legacy_tasks_still_load() {
        let mut task = sample_task("task-att", "default", 200);
        task.attachments.push(AttachmentDto {
            id: "id-notes".into(),
            name: "notes.md".into(),
            path: "/attachments/notes.md".into(),
            mime: "text/markdown".into(),
            kind: "file".into(),
            size: 10,
        });
        assert!(
            build_step_prompt(&task, 1).contains("/attachments/notes.md"),
            "step prompt should tell the agent where the attachment is"
        );
        assert!(
            build_plan_prompt_with_attachments("goal", "/repo", "", &task.attachments)
                .contains("notes.md")
        );
        let legacy = serde_json::json!({
            "id": "legacy",
            "profile": "default",
            "goal": "g",
            "workspace": "/tmp",
            "provider": "openai",
            "model": "gpt-4o",
            "autonomy": "sandbox",
            "status": "running",
            "plan": [],
            "summary": null,
            "created_at": 1,
            "updated_at": 1
        });
        let loaded: CoworkTask =
            serde_json::from_value(legacy).expect("legacy task without attachments");
        assert!(loaded.attachments.is_empty());
    }

    #[test]
    fn cowork_task_effort_is_backward_compatible() {
        let mut task = sample_task("task-legacy", "default", 200);
        let serialized = serde_json::to_value(&task).expect("serialize task");
        assert!(serialized.get("effort").is_none());

        let mut legacy_json = serialized;
        legacy_json
            .as_object_mut()
            .expect("object")
            .remove("effort");
        let deserialized: CoworkTask =
            serde_json::from_value(legacy_json).expect("deserialize legacy task without effort");
        assert_eq!(deserialized.effort, None);

        task.effort = Some("high".to_string());
        let with_effort = serde_json::to_string(&task).expect("serialize task with effort");
        assert!(with_effort.contains("\"effort\":\"high\""));
        let roundtrip: CoworkTask =
            serde_json::from_str(&with_effort).expect("deserialize task with effort");
        assert_eq!(roundtrip.effort.as_deref(), Some("high"));
    }
}
