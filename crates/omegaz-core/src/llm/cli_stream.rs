//! Run an agentic CLI (Claude Code, Antigravity, Gemini CLI, OpenCode) in its JSON
//! streaming mode and turn its NDJSON lines into text chunks plus live activity
//! ("Reading src/main.rs", "Running cargo test").
//!
//! The CLIs do their own tool calls internally. In plain-text mode we only saw the final
//! answer after the process exited, so a slow turn looked frozen. Each CLI uses a slightly
//! different event schema; the parser is deliberately tolerant and, if it recognises
//! nothing, falls back to the raw stdout so an answer is never lost.

use std::collections::HashSet;
use std::future::Future;
use std::pin::Pin;
use std::process::Stdio;
use std::sync::Arc;

use anyhow::{Context, Result, bail};
use serde_json::Value;
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::process::Command;

use super::{LlmResponse, Usage};

/// What the CLI agent is doing right now.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ProviderActivity {
    /// A tool started, e.g. `Read` with detail `src/main.rs`
    ToolStart {
        tool: String,
        /// the concrete target: command line, file path, pattern, URL…
        detail: Option<String>,
        /// the agent's own one-line description, when the CLI provides one
        summary: Option<String>,
    },
    /// The most recent tool finished
    ToolEnd {
        ok: bool,
        /// why it failed, e.g. "user denied permission for write_file(…)"
        error: Option<String>,
    },
}

fn tool_end(ok: bool, error: Option<String>) -> CliEvent {
    CliEvent::Activity(ProviderActivity::ToolEnd {
        ok,
        error: if ok {
            None
        } else {
            error.map(|e| truncate_chars(e.trim(), 400))
        },
    })
}

/// One recognised event from a CLI's JSON stream.
#[derive(Debug, Clone)]
enum CliEvent {
    /// Incremental text (true streaming)
    TextDelta(String),
    /// A complete assistant text block (CLIs without partial messages)
    TextBlock(String),
    Activity(ProviderActivity),
    /// Final answer and/or usage
    Final {
        text: Option<String>,
        usage: Option<Usage>,
        is_error: bool,
    },
}

/// Spawn `cmd`, stream its stdout as NDJSON, and report text + activity as it happens.
///
/// `label` names the CLI in error messages (e.g. "claude").
pub async fn run_cli_streaming(
    mut cmd: Command,
    label: &str,
    on_chunk: &mut (dyn for<'a> FnMut(&'a str) + Send),
    on_activity: &mut (dyn for<'a> FnMut(&'a ProviderActivity) + Send),
) -> Result<LlmResponse> {
    cmd.stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        // Stop / cancel drops this future: make sure the CLI process dies with it
        .kill_on_drop(true);

    let mut child = cmd
        .spawn()
        .with_context(|| format!("รันคำสั่ง `{label}` ไม่ได้ — ตรวจสอบว่าติดตั้งแล้วและอยู่ใน PATH"))?;

    let stdout = child.stdout.take().context("ไม่มี stdout จาก CLI")?;
    let mut stderr = child.stderr.take().context("ไม่มี stderr จาก CLI")?;
    let stderr_task = tokio::spawn(async move {
        let mut buf = String::new();
        let _ = stderr.read_to_string(&mut buf).await;
        buf
    });

    let mut state = StreamState::default();
    let mut ctx = ParseCtx::default();
    let mut lines = BufReader::new(stdout).lines();
    while let Some(line) = lines.next_line().await.context("อ่าน output ของ CLI ไม่ได้")?
    {
        state.raw.push_str(&line);
        state.raw.push('\n');
        for event in parse_line(&line, &mut ctx) {
            state.apply(event, on_chunk, on_activity);
        }
    }

    finish(child, stderr_task, state, label).await
}

async fn finish(
    mut child: tokio::process::Child,
    stderr_task: tokio::task::JoinHandle<String>,
    state: StreamState,
    label: &str,
) -> Result<LlmResponse> {
    let status = child.wait().await.context("รอ CLI จบการทำงานไม่ได้")?;
    let stderr_text = stderr_task.await.unwrap_or_default();

    if !status.success() {
        let detail = if stderr_text.trim().is_empty() {
            state.error_text.clone().unwrap_or_default()
        } else {
            stderr_text.trim().to_string()
        };
        bail!("คำสั่ง `{label}` จบด้วย error ({status}): {detail}");
    }
    if state.final_is_error {
        bail!(
            "`{label}` รายงาน error: {}",
            state.final_text.clone().unwrap_or_default()
        );
    }

    Ok(state.into_response())
}

/// A CLI agent asking to use a tool (write a file, run a command…).
#[derive(Debug, Clone)]
pub struct PermissionRequest {
    /// the CLI's request id, echoed back in the answer
    pub id: String,
    /// tool name as the CLI calls it, e.g. `Write`, `Bash`
    pub tool: String,
    /// the tool's full input (file content, command line…), for previews
    pub input: Value,
    /// the concrete target, e.g. the file path or command line
    pub detail: Option<String>,
    /// the CLI's own short description, when given
    pub description: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PermissionDecision {
    Allow,
    /// refuse, with a reason the model gets to see
    Deny(String),
}

/// Asked once per tool use; the CLI waits until the future resolves.
pub type PermissionHandler = Arc<
    dyn Fn(PermissionRequest) -> Pin<Box<dyn Future<Output = PermissionDecision> + Send>>
        + Send
        + Sync,
>;

/// Turn a `can_use_tool` control request into a [`PermissionRequest`].
fn parse_permission_request(ev: &Value) -> Option<PermissionRequest> {
    let id = ev.get("request_id")?.as_str()?.to_string();
    let req = ev.get("request")?;
    if req.get("subtype")?.as_str()? != "can_use_tool" {
        return None;
    }
    let tool = req
        .get("display_name")
        .or_else(|| req.get("tool_name"))
        .and_then(Value::as_str)
        .unwrap_or("tool")
        .to_string();
    let input = req.get("input").cloned().unwrap_or(Value::Null);
    Some(PermissionRequest {
        id,
        detail: summarize_tool_input(&input),
        description: req
            .get("description")
            .and_then(Value::as_str)
            .map(str::to_string)
            .filter(|d| !d.trim().is_empty()),
        tool,
        input,
    })
}

/// The JSON line answering a control request.
fn control_response(request_id: &str, body: Value) -> String {
    serde_json::json!({
        "type": "control_response",
        "response": { "subtype": "success", "request_id": request_id, "response": body }
    })
    .to_string()
}

fn permission_answer(req: &PermissionRequest, decision: &PermissionDecision) -> String {
    let body = match decision {
        PermissionDecision::Allow => {
            serde_json::json!({ "behavior": "allow", "updatedInput": req.input })
        }
        PermissionDecision::Deny(reason) => {
            serde_json::json!({ "behavior": "deny", "message": reason })
        }
    };
    control_response(&req.id, body)
}

/// Like [`run_cli_streaming`], for a CLI speaking the bidirectional stream-json protocol
/// (Claude Code with `--input-format stream-json --permission-prompt-tool stdio`):
/// the prompt goes in on stdin, and each tool-permission request is answered by
/// `on_permission` while the CLI waits.
pub async fn run_cli_interactive(
    mut cmd: Command,
    label: &str,
    prompt: &str,
    on_permission: PermissionHandler,
    on_chunk: &mut (dyn for<'a> FnMut(&'a str) + Send),
    on_activity: &mut (dyn for<'a> FnMut(&'a ProviderActivity) + Send),
) -> Result<LlmResponse> {
    cmd.stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    let mut child = cmd
        .spawn()
        .with_context(|| format!("รันคำสั่ง `{label}` ไม่ได้ — ตรวจสอบว่าติดตั้งแล้วและอยู่ใน PATH"))?;

    let mut stdin = Some(child.stdin.take().context("ไม่มี stdin ของ CLI")?);
    let stdout = child.stdout.take().context("ไม่มี stdout จาก CLI")?;
    let mut stderr = child.stderr.take().context("ไม่มี stderr จาก CLI")?;
    let stderr_task = tokio::spawn(async move {
        let mut buf = String::new();
        let _ = stderr.read_to_string(&mut buf).await;
        buf
    });

    let user = serde_json::json!({
        "type": "user",
        "message": { "role": "user", "content": prompt },
    });
    if let Some(w) = stdin.as_mut() {
        w.write_all(format!("{user}\n").as_bytes())
            .await
            .context("ส่ง prompt ให้ CLI ไม่ได้")?;
        w.flush().await.ok();
    }

    let mut state = StreamState::default();
    let mut ctx = ParseCtx::default();
    let mut lines = BufReader::new(stdout).lines();
    while let Some(line) = lines.next_line().await.context("อ่าน output ของ CLI ไม่ได้")?
    {
        let parsed: Option<Value> = serde_json::from_str(line.trim()).ok();
        match parsed
            .as_ref()
            .and_then(|v| v.get("type"))
            .and_then(Value::as_str)
        {
            Some("control_request") => {
                let ev = parsed.as_ref().expect("parsed");
                let answer = match parse_permission_request(ev) {
                    Some(req) => {
                        let decision = on_permission(req.clone()).await;
                        permission_answer(&req, &decision)
                    }
                    // anything else we don't implement: answer so the CLI never hangs
                    None => {
                        let id = ev.get("request_id").and_then(Value::as_str).unwrap_or("");
                        serde_json::json!({
                            "type": "control_response",
                            "response": { "subtype": "error", "request_id": id,
                                          "error": "not supported by omegaZ" }
                        })
                        .to_string()
                    }
                };
                if let Some(w) = stdin.as_mut() {
                    let _ = w.write_all(format!("{answer}\n").as_bytes()).await;
                    let _ = w.flush().await;
                }
                continue;
            }
            Some("control_response") | Some("control_cancel_request") => continue,
            Some("result") => {
                // turn finished: closing stdin lets the CLI exit
                stdin = None;
            }
            _ => {}
        }
        state.raw.push_str(&line);
        state.raw.push('\n');
        for event in parse_line(&line, &mut ctx) {
            state.apply(event, on_chunk, on_activity);
        }
    }
    drop(stdin);
    finish(child, stderr_task, state, label).await
}

#[derive(Default)]
struct StreamState {
    raw: String,
    deltas: String,
    blocks: Vec<String>,
    final_text: Option<String>,
    final_is_error: bool,
    error_text: Option<String>,
    usage: Option<Usage>,
    recognised: bool,
}

impl StreamState {
    fn apply(
        &mut self,
        event: CliEvent,
        on_chunk: &mut (dyn for<'a> FnMut(&'a str) + Send),
        on_activity: &mut (dyn for<'a> FnMut(&'a ProviderActivity) + Send),
    ) {
        self.recognised = true;
        match event {
            CliEvent::TextDelta(t) => {
                on_chunk(&t);
                self.deltas.push_str(&t);
            }
            CliEvent::TextBlock(t) => {
                // with partial messages the same text already arrived as deltas
                if self.deltas.is_empty() {
                    if !self.blocks.is_empty() {
                        on_chunk("\n\n");
                    }
                    on_chunk(&t);
                }
                self.blocks.push(t);
            }
            CliEvent::Activity(a) => on_activity(&a),
            CliEvent::Final {
                text,
                usage,
                is_error,
            } => {
                if text.as_deref().is_some_and(|t| !t.trim().is_empty()) {
                    self.final_text = text;
                }
                if usage.is_some() {
                    self.usage = usage;
                }
                self.final_is_error |= is_error;
                if is_error && self.error_text.is_none() {
                    self.error_text = self.final_text.clone();
                }
            }
        }
    }

    fn into_response(self) -> LlmResponse {
        let text = if let Some(t) = self.final_text {
            t
        } else if !self.blocks.is_empty() {
            // the last block is the answer; earlier ones are narration between tools
            self.blocks.last().cloned().unwrap_or_default()
        } else if !self.deltas.is_empty() {
            self.deltas
        } else if !self.recognised {
            // not JSON we understand (older CLI, changed flags): keep the raw answer
            self.raw
        } else {
            String::new()
        };
        LlmResponse {
            text: text.trim().to_string(),
            usage: self.usage,
        }
    }
}

/// Per-stream memory for CLIs that send several updates per step (Antigravity).
#[derive(Default)]
struct ParseCtx {
    started: HashSet<u64>,
    finished: HashSet<u64>,
}

/// Parse one NDJSON line from any supported CLI. Unknown lines yield no events.
fn parse_line(line: &str, ctx: &mut ParseCtx) -> Vec<CliEvent> {
    let Ok(v) = serde_json::from_str::<Value>(line.trim()) else {
        return Vec::new();
    };
    // Antigravity (`agy`) uses {"event": "...", "<event>": {...}} instead of {"type": ...}
    if let Some(event) = v.get("event").and_then(Value::as_str) {
        return parse_agy_event(event, &v, ctx);
    }
    let kind = v.get("type").and_then(Value::as_str).unwrap_or_default();
    let mut out = Vec::new();

    match kind {
        // ---- Claude Code / Antigravity (stream-json) ----
        "stream_event" => {
            let delta = &v["event"]["delta"];
            if delta["type"] == "text_delta"
                && let Some(t) = delta["text"].as_str()
            {
                out.push(CliEvent::TextDelta(t.to_string()));
            }
        }
        "assistant" => {
            for block in v["message"]["content"].as_array().into_iter().flatten() {
                match block["type"].as_str() {
                    Some("text") => {
                        if let Some(t) = block["text"].as_str().filter(|t| !t.trim().is_empty()) {
                            out.push(CliEvent::TextBlock(t.to_string()));
                        }
                    }
                    Some("tool_use") => out.push(tool_start(&block["name"], &block["input"])),
                    _ => {}
                }
            }
        }
        "user" => {
            for block in v["message"]["content"].as_array().into_iter().flatten() {
                if block["type"] == "tool_result" {
                    let ok = !block["is_error"].as_bool().unwrap_or(false);
                    out.push(tool_end(ok, text_of(&block["content"])));
                }
            }
        }
        "result" => {
            let is_error = v["is_error"].as_bool().unwrap_or(false)
                || v["status"].as_str().is_some_and(|s| s == "error");
            out.push(CliEvent::Final {
                text: v["result"].as_str().map(str::to_string),
                usage: parse_usage(&v["usage"]).or_else(|| parse_usage(&v["stats"])),
                is_error,
            });
        }

        // ---- Gemini CLI (stream-json) ----
        "message" => {
            if v["role"] == "assistant"
                && let Some(t) = v["content"].as_str()
            {
                if v["delta"].as_bool().unwrap_or(false) {
                    out.push(CliEvent::TextDelta(t.to_string()));
                } else if !t.trim().is_empty() {
                    out.push(CliEvent::TextBlock(t.to_string()));
                }
            }
        }
        "tool_use" if v.get("tool_name").is_some() => {
            out.push(tool_start(&v["tool_name"], &v["parameters"]));
        }
        "tool_result" => {
            let ok = v["status"].as_str().is_none_or(|s| s != "error");
            let error = v["error"]["message"]
                .as_str()
                .map(str::to_string)
                .or_else(|| text_of(&v["output"]));
            out.push(tool_end(ok, error));
        }

        // ---- OpenCode (run --format json) ----
        "tool_use" => {
            let part = &v["part"];
            out.push(tool_start(&part["tool"], &part["state"]["input"]));
            match part["state"]["status"].as_str() {
                Some("completed") => out.push(tool_end(true, None)),
                Some("error") => out.push(tool_end(false, text_of(&part["state"]["error"]))),
                _ => {}
            }
        }
        "text" => {
            if let Some(t) = v["part"]["text"].as_str().filter(|t| !t.trim().is_empty()) {
                out.push(CliEvent::TextBlock(t.to_string()));
            }
        }
        "step_finish" => {
            if let Some(usage) = parse_usage(&v["part"]["tokens"]) {
                out.push(CliEvent::Final {
                    text: None,
                    usage: Some(usage),
                    is_error: false,
                });
            }
        }

        _ => {}
    }
    out
}

/// Antigravity CLI stream-json, e.g.
/// `{"event":"step_update","step_update":{"step_index":1,"state":"ACTIVE","step_type":"agent_response","text_delta":"OK"}}`
/// `{"event":"result","result":{"status":"SUCCESS","response":"OK\n","usage":{...}}}`
fn parse_agy_event(event: &str, v: &Value, ctx: &mut ParseCtx) -> Vec<CliEvent> {
    let mut out = Vec::new();
    match event {
        "step_update" => {
            let step = &v["step_update"];
            let step_type = step["step_type"].as_str().unwrap_or_default();
            let state = step["state"].as_str().unwrap_or_default();
            let index = step["step_index"].as_u64().unwrap_or(u64::MAX);

            if step_type == "agent_response" {
                if let Some(t) = step["text_delta"].as_str().filter(|t| !t.is_empty()) {
                    out.push(CliEvent::TextDelta(t.to_string()));
                }
            } else if step_type != "user_input" {
                // The real tool (read_file, run_command…) sits in a nested tool call whose
                // arguments are a JSON string; the step_type itself can be generic.
                let call = find_tool_call(step);
                let ended = matches!(
                    state,
                    "DONE" | "ERROR" | "CANCELED" | "CANCELLED" | "FAILED"
                );
                let looks_like_tool = call.is_some() || is_agy_tool_step(step_type);
                let has_args = summarize_tool_input(&agy_tool_args(step)).is_some();
                if looks_like_tool
                    && !ctx.started.contains(&index)
                    && (call.is_some() || has_args || ended)
                {
                    ctx.started.insert(index);
                    let (name, args) =
                        call.unwrap_or_else(|| (step_type.to_string(), agy_tool_args(step)));
                    out.push(tool_start(&Value::from(name), &args));
                }
                if ended && ctx.started.contains(&index) && ctx.finished.insert(index) {
                    out.push(tool_end(state == "DONE", find_error(step)));
                }
            }
        }
        "result" => {
            let r = &v["result"];
            let status = r["status"].as_str().unwrap_or("SUCCESS");
            out.push(CliEvent::Final {
                text: r["response"].as_str().map(str::to_string),
                usage: parse_usage(&r["usage"]),
                is_error: !status.eq_ignore_ascii_case("success"),
            });
        }
        "error" => out.push(CliEvent::Final {
            text: v["error"]["message"]
                .as_str()
                .or_else(|| v["message"].as_str())
                .map(str::to_string),
            usage: None,
            is_error: true,
        }),
        _ => {}
    }
    out
}

/// Antigravity step types that are tool work (from its CORTEX_STEP_TYPE_* names), as
/// opposed to bookkeeping steps like user_input / agent_response / task_boundary.
fn is_agy_tool_step(step_type: &str) -> bool {
    const NOT_TOOLS: &[&str] = &[
        "",
        "user_input",
        "agent_response",
        "planner_response",
        "system_message",
        "task_boundary",
        "suggested_responses",
        "checkpoint",
        "wait",
        "ephemeral_message",
    ];
    if NOT_TOOLS.contains(&step_type) {
        return false;
    }
    [
        "command", "shell", "exec", "view", "grep", "find", "list", "write", "replace", "read",
        "search", "tool", "browser", "edit", "file", "url", "mcp",
    ]
    .iter()
    .any(|k| step_type.contains(k))
}

/// Antigravity puts tool arguments either on the step itself or in a nested object; look
/// at the step and one level down for the usual argument names.
fn agy_tool_args(step: &Value) -> Value {
    if summarize_tool_input(step).is_some() {
        return step.clone();
    }
    step.as_object()
        .into_iter()
        .flat_map(|o| o.values())
        .find(|nested| nested.is_object() && summarize_tool_input(nested).is_some())
        .cloned()
        .unwrap_or(Value::Null)
}

fn tool_start(name: &Value, input: &Value) -> CliEvent {
    let summary = get_ci(input, &["toolSummary", "summary"])
        .map(|s| truncate_chars(&s.split_whitespace().collect::<Vec<_>>().join(" "), 140));
    CliEvent::Activity(ProviderActivity::ToolStart {
        tool: name
            .as_str()
            .filter(|n| !n.trim().is_empty())
            .unwrap_or("tool")
            .to_string(),
        detail: summarize_tool_input(input),
        summary,
    })
}

/// Case/underscore-insensitive string lookup: "CommandLine", "command_line" and
/// "commandLine" all match "commandline".
pub(crate) fn get_ci(input: &Value, names: &[&str]) -> Option<String> {
    let norm = |k: &str| k.to_ascii_lowercase().replace(['_', '-'], "");
    let obj = input.as_object()?;
    names.iter().find_map(|name| {
        let want = norm(name);
        obj.iter()
            .find(|(k, _)| norm(k) == want)
            .and_then(|(_, v)| v.as_str())
            .filter(|s| !s.trim().is_empty())
            .map(str::to_string)
    })
}

/// Find `{ "name": "...", "arguments": ... }` anywhere in an Antigravity step. Arguments
/// may be an object or a JSON-encoded string.
fn find_tool_call(v: &Value) -> Option<(String, Value)> {
    fn walk(v: &Value, depth: usize) -> Option<(String, Value)> {
        if depth > 5 {
            return None;
        }
        match v {
            Value::Object(obj) => {
                let name = get_ci(v, &["name", "toolName", "tool_name"]);
                let args = ["arguments", "args", "argumentsJson", "input", "parameters"]
                    .iter()
                    .find_map(|k| {
                        obj.iter()
                            .find(|(key, _)| {
                                key.eq_ignore_ascii_case(k)
                                    || key.replace('_', "").eq_ignore_ascii_case(k)
                            })
                            .map(|(_, val)| val)
                    });
                if let (Some(name), Some(args)) = (name, args) {
                    let parsed = match args {
                        Value::String(s) => serde_json::from_str(s).unwrap_or(Value::Null),
                        other => other.clone(),
                    };
                    return Some((name, parsed));
                }
                obj.values().find_map(|child| walk(child, depth + 1))
            }
            Value::Array(items) => items.iter().find_map(|child| walk(child, depth + 1)),
            _ => None,
        }
    }
    walk(v, 0)
}

/// First error message anywhere in a step (keys containing "error"; strings or objects
/// with a message field).
fn find_error(v: &Value) -> Option<String> {
    fn walk(v: &Value, depth: usize) -> Option<String> {
        if depth > 5 {
            return None;
        }
        let obj = v.as_object()?;
        for (k, val) in obj {
            if k.to_ascii_lowercase().contains("error") {
                if let Some(s) = val.as_str().filter(|s| !s.trim().is_empty()) {
                    return Some(s.to_string());
                }
                if let Some(s) = get_ci(
                    val,
                    &[
                        "userErrorMessage",
                        "message",
                        "shortError",
                        "errorMessage",
                        "details",
                    ],
                ) {
                    return Some(s);
                }
            }
        }
        obj.values().find_map(|child| walk(child, depth + 1))
    }
    walk(v, 0)
}

/// Text from a tool result `content`: a string, or an array of `{type:"text", text}`.
fn text_of(v: &Value) -> Option<String> {
    match v {
        Value::String(s) if !s.trim().is_empty() => Some(s.clone()),
        Value::Array(items) => {
            let joined: Vec<&str> = items.iter().filter_map(|i| i["text"].as_str()).collect();
            (!joined.is_empty()).then(|| joined.join("\n"))
        }
        Value::Object(_) => get_ci(v, &["message", "text"]),
        _ => None,
    }
}

/// Pick the most telling argument of a tool call: the command, file, pattern, URL…
pub(crate) fn summarize_tool_input(input: &Value) -> Option<String> {
    const KEYS: &[&str] = &[
        "command_line",
        "command",
        "file_path",
        "absolute_path",
        "target_file",
        "path",
        "search_path",
        "directory_path",
        "pattern",
        "url",
        "query",
        "description",
        "prompt",
    ];
    let value = get_ci(input, KEYS)?;
    let one_line = value.split_whitespace().collect::<Vec<_>>().join(" ");
    Some(truncate_chars(&one_line, 140))
}

fn truncate_chars(s: &str, max: usize) -> String {
    if s.chars().count() <= max {
        return s.to_string();
    }
    let cut: String = s.chars().take(max.saturating_sub(1)).collect();
    format!("{cut}…")
}

fn parse_usage(v: &Value) -> Option<Usage> {
    let num = |keys: &[&str]| -> u32 {
        keys.iter()
            .find_map(|k| v.get(*k).and_then(Value::as_u64))
            .unwrap_or(0)
            .min(u32::MAX as u64) as u32
    };
    if !v.is_object() {
        return None;
    }
    let usage = Usage {
        prompt_tokens: num(&["input_tokens", "input", "prompt_tokens"]),
        output_tokens: num(&["output_tokens", "output", "candidates_tokens"]),
        cached_tokens: num(&[
            "cache_read_input_tokens",
            "cache_read_tokens",
            "cached",
            "cached_tokens",
        ]),
    };
    (usage.prompt_tokens > 0 || usage.output_tokens > 0).then_some(usage)
}

#[cfg(test)]
mod tests {
    /// A fake `claude` speaking the stdin/stdout control protocol: reads the prompt,
    /// asks permission for Write, reports the answer as text, then waits for stdin EOF.
    #[cfg(unix)]
    #[tokio::test]
    async fn interactive_run_answers_permission_requests() {
        let script = r#"
read -r prompt
case "$prompt" in *'"type":"user"'*) ;; *) echo "bad prompt" >&2; exit 3;; esac
echo '{"type":"control_request","request_id":"r1","request":{"subtype":"can_use_tool","tool_name":"Write","input":{"file_path":"/tmp/a.txt","content":"hi"}}}'
read -r answer
case "$answer" in
  *'"behavior":"allow"'*) word=ALLOWED ;;
  *'"behavior":"deny"'*) word=DENIED ;;
  *) word=UNKNOWN ;;
esac
printf '{"type":"assistant","message":{"content":[{"type":"text","text":"%s"}]}}\n' "$word"
printf '{"type":"result","subtype":"success","is_error":false,"result":"%s"}\n' "$word"
cat > /dev/null
"#;
        for (decision, expected) in [
            (PermissionDecision::Allow, "ALLOWED"),
            (PermissionDecision::Deny("no".into()), "DENIED"),
        ] {
            let mut cmd = Command::new("sh");
            cmd.arg("-c").arg(script);
            let seen = Arc::new(std::sync::Mutex::new(Vec::new()));
            let seen2 = seen.clone();
            let handler: PermissionHandler = Arc::new(move |req: PermissionRequest| {
                seen2
                    .lock()
                    .unwrap()
                    .push((req.tool.clone(), req.detail.clone()));
                let d = decision.clone();
                Box::pin(async move { d })
            });
            let resp = tokio::time::timeout(
                std::time::Duration::from_secs(10),
                run_cli_interactive(cmd, "fake", "hello", handler, &mut |_| {}, &mut |_| {}),
            )
            .await
            .expect("must not hang")
            .expect("run ok");
            assert_eq!(resp.text.trim(), expected);
            assert_eq!(
                seen.lock().unwrap().as_slice(),
                &[("Write".to_string(), Some("/tmp/a.txt".to_string()))]
            );
        }
    }

    #[test]
    fn parses_can_use_tool_request_and_builds_answers() {
        let ev: Value = serde_json::from_str(r#"{"type":"control_request","request_id":"r1","request":{"subtype":"can_use_tool","tool_name":"Write","display_name":"Write","input":{"file_path":"/tmp/x/hello.txt","content":"hi"},"description":"hello.txt","permission_suggestions":[],"tool_use_id":"t1"}}"#).unwrap();
        let req = parse_permission_request(&ev).expect("request");
        assert_eq!(req.id, "r1");
        assert_eq!(req.tool, "Write");
        assert_eq!(req.detail.as_deref(), Some("/tmp/x/hello.txt"));
        assert_eq!(req.description.as_deref(), Some("hello.txt"));

        let allow: Value =
            serde_json::from_str(&permission_answer(&req, &PermissionDecision::Allow)).unwrap();
        assert_eq!(allow["type"], "control_response");
        assert_eq!(allow["response"]["request_id"], "r1");
        assert_eq!(allow["response"]["response"]["behavior"], "allow");
        assert_eq!(
            allow["response"]["response"]["updatedInput"]["content"],
            "hi"
        );

        let deny: Value = serde_json::from_str(&permission_answer(
            &req,
            &PermissionDecision::Deny("no".into()),
        ))
        .unwrap();
        assert_eq!(deny["response"]["response"]["behavior"], "deny");
        assert_eq!(deny["response"]["response"]["message"], "no");

        let other: Value = serde_json::from_str(
            r#"{"type":"control_request","request_id":"r2","request":{"subtype":"hook_callback"}}"#,
        )
        .unwrap();
        assert!(parse_permission_request(&other).is_none());
    }

    use super::*;

    fn collect(lines: &[&str]) -> (String, Vec<ProviderActivity>, LlmResponse) {
        let mut chunks = String::new();
        let mut acts = Vec::new();
        let mut state = StreamState::default();
        let mut ctx = ParseCtx::default();
        {
            let mut on_chunk = |t: &str| chunks.push_str(t);
            let mut on_act = |a: &ProviderActivity| acts.push(a.clone());
            for line in lines {
                state.raw.push_str(line);
                state.raw.push('\n');
                for e in parse_line(line, &mut ctx) {
                    state.apply(e, &mut on_chunk, &mut on_act);
                }
            }
        }
        (chunks, acts, state.into_response())
    }

    #[test]
    fn claude_code_stream_json_with_tools_and_partial_messages() {
        let (chunks, acts, resp) = collect(&[
            r#"{"type":"system","subtype":"init","model":"x"}"#,
            r#"{"type":"assistant","message":{"content":[{"type":"tool_use","id":"t1","name":"Read","input":{"file_path":"/repo/src/main.rs"}}]}}"#,
            r#"{"type":"user","message":{"content":[{"type":"tool_result","tool_use_id":"t1","content":"..."}]}}"#,
            r#"{"type":"assistant","message":{"content":[{"type":"tool_use","id":"t2","name":"Bash","input":{"command":"cargo   test\n --quiet","description":"Run tests"}}]}}"#,
            r#"{"type":"user","message":{"content":[{"type":"tool_result","tool_use_id":"t2","is_error":true}]}}"#,
            r#"{"type":"stream_event","event":{"type":"content_block_delta","delta":{"type":"text_delta","text":"All "}}}"#,
            r#"{"type":"stream_event","event":{"type":"content_block_delta","delta":{"type":"text_delta","text":"good"}}}"#,
            r#"{"type":"assistant","message":{"content":[{"type":"text","text":"All good"}]}}"#,
            r#"{"type":"result","subtype":"success","is_error":false,"result":"All good","usage":{"input_tokens":120,"output_tokens":8,"cache_read_input_tokens":100}}"#,
        ]);
        assert_eq!(chunks, "All good", "text block not duplicated after deltas");
        assert_eq!(
            acts,
            vec![
                ProviderActivity::ToolStart {
                    tool: "Read".into(),
                    detail: Some("/repo/src/main.rs".into()),
                    summary: None,
                },
                ProviderActivity::ToolEnd {
                    ok: true,
                    error: None
                },
                ProviderActivity::ToolStart {
                    tool: "Bash".into(),
                    detail: Some("cargo test --quiet".into()),
                    summary: None,
                },
                ProviderActivity::ToolEnd {
                    ok: false,
                    error: None
                },
            ]
        );
        assert_eq!(resp.text, "All good");
        let u = resp.usage.unwrap();
        assert_eq!(
            (u.prompt_tokens, u.output_tokens, u.cached_tokens),
            (120, 8, 100)
        );
    }

    #[test]
    fn claude_without_partial_messages_streams_whole_blocks_and_keeps_last_as_answer() {
        let (chunks, _, resp) = collect(&[
            r#"{"type":"assistant","message":{"content":[{"type":"text","text":"Let me check."}]}}"#,
            r#"{"type":"assistant","message":{"content":[{"type":"text","text":"Done: 3 files."}]}}"#,
        ]);
        assert_eq!(chunks, "Let me check.\n\nDone: 3 files.");
        assert_eq!(resp.text, "Done: 3 files.");
    }

    /// Captured from `agy --output-format stream-json --print "Reply with exactly: OK"`
    /// (agy 1.5.29); the tool step is shaped after its step_update fields.
    #[test]
    fn antigravity_stream_json() {
        let (chunks, acts, resp) = collect(&[
            r#"{"event":"init","conversation_id":"c","init":{"cwd":"/tmp","tools":["ask_custom_permission"],"permission_mode":"request-review"}}"#,
            r#"{"event":"step_update","step_update":{"conversation_id":"c","step_index":0,"state":"DONE","step_type":"user_input"}}"#,
            r#"{"event":"step_update","step_update":{"step_index":1,"state":"ACTIVE","step_type":"run_command","command_line":"cargo test"}}"#,
            r#"{"event":"step_update","step_update":{"step_index":1,"state":"ACTIVE","step_type":"run_command","command_line":"cargo test"}}"#,
            r#"{"event":"step_update","step_update":{"step_index":1,"state":"DONE","step_type":"run_command"}}"#,
            r#"{"event":"step_update","step_update":{"step_index":2,"state":"ACTIVE","step_type":"view_file","view_file":{"absolute_path":"/repo/src/lib.rs"}}}"#,
            r#"{"event":"step_update","step_update":{"step_index":2,"state":"ERROR","step_type":"view_file"}}"#,
            r#"{"event":"step_update","step_update":{"conversation_id":"c","step_index":3,"state":"ACTIVE","step_type":"agent_response","text_delta":"OK"}}"#,
            r#"{"event":"step_update","step_update":{"conversation_id":"c","step_index":3,"state":"DONE","step_type":"agent_response","text_delta":"\n","duration_seconds":3.79,"usage":{"input_tokens":2259,"output_tokens":22,"thinking_tokens":20,"cache_read_tokens":13281,"total_tokens":2281}}}"#,
            r#"{"event":"result","result":{"conversation_id":"c","status":"SUCCESS","response":"OK\n","duration_seconds":3.83,"num_turns":1,"usage":{"input_tokens":2259,"output_tokens":22,"thinking_tokens":20,"cache_read_tokens":13281,"total_tokens":2281}}}"#,
        ]);
        assert_eq!(chunks, "OK\n");
        assert_eq!(resp.text, "OK");
        assert_eq!(
            acts,
            vec![
                ProviderActivity::ToolStart {
                    tool: "run_command".into(),
                    detail: Some("cargo test".into()),
                    summary: None,
                },
                ProviderActivity::ToolEnd {
                    ok: true,
                    error: None
                },
                ProviderActivity::ToolStart {
                    tool: "view_file".into(),
                    detail: Some("/repo/src/lib.rs".into()),
                    summary: None,
                },
                ProviderActivity::ToolEnd {
                    ok: false,
                    error: None
                },
            ],
            "repeated ACTIVE updates for one step start it only once"
        );
        let u = resp.usage.unwrap();
        assert_eq!(
            (u.prompt_tokens, u.output_tokens, u.cached_tokens),
            (2259, 22, 13281)
        );
    }

    /// Shaped after a real Antigravity conversation: the tool call is nested, its
    /// arguments are a JSON string with PascalCase keys and a toolSummary, and a denied
    /// write carries the permission error.
    #[test]
    fn antigravity_nested_tool_calls_with_summary_and_error() {
        let (_, acts, _) = collect(&[
            r#"{"event":"step_update","step_update":{"step_index":4,"state":"ACTIVE","step_type":"generic"}}"#,
            r#"{"event":"step_update","step_update":{"step_index":4,"state":"ACTIVE","step_type":"generic","generic":{"tool_call":{"id":"call_1","name":"run_command","arguments":"{\"CommandLine\":\"ls -la ~/.omegaz/themes\",\"WaitMsBeforeAsync\":5000,\"toolSummary\":\"List existing OmegaZ themes\"}"}}}}"#,
            r#"{"event":"step_update","step_update":{"step_index":4,"state":"DONE","step_type":"generic"}}"#,
            r#"{"event":"step_update","step_update":{"step_index":8,"state":"ACTIVE","step_type":"generic","generic":{"tool_call":{"name":"write_file","arguments":"{\"Path\":\"/Users/me/.omegaz/themes/neon.toml\",\"Content\":\"id = 1\"}"}}}}"#,
            r#"{"event":"step_update","step_update":{"step_index":8,"state":"CANCELED","step_type":"generic","error_details":{"user_error_message":"permission check failed for write_file: user denied permission"}}}"#,
        ]);
        assert_eq!(
            acts,
            vec![
                ProviderActivity::ToolStart {
                    tool: "run_command".into(),
                    detail: Some("ls -la ~/.omegaz/themes".into()),
                    summary: Some("List existing OmegaZ themes".into()),
                },
                ProviderActivity::ToolEnd {
                    ok: true,
                    error: None
                },
                ProviderActivity::ToolStart {
                    tool: "write_file".into(),
                    detail: Some("/Users/me/.omegaz/themes/neon.toml".into()),
                    summary: None,
                },
                ProviderActivity::ToolEnd {
                    ok: false,
                    error: Some(
                        "permission check failed for write_file: user denied permission".into()
                    ),
                },
            ],
            "a step with no tool info yet does not start until the call shows up"
        );
    }

    #[test]
    fn claude_failed_tool_result_carries_its_error_text() {
        let mut ctx = ParseCtx::default();
        let events = parse_line(
            r#"{"type":"user","message":{"content":[{"type":"tool_result","is_error":true,"content":[{"type":"text","text":"Exit code 1: no such file"}]}]}}"#,
            &mut ctx,
        );
        match &events[0] {
            CliEvent::Activity(ProviderActivity::ToolEnd { ok, error }) => {
                assert!(!ok);
                assert_eq!(error.as_deref(), Some("Exit code 1: no such file"));
            }
            other => panic!("unexpected {other:?}"),
        }
    }

    #[test]
    fn antigravity_failed_result_is_an_error() {
        let mut ctx = ParseCtx::default();
        let events = parse_line(
            r#"{"event":"result","result":{"status":"FAILED","response":"quota exceeded"}}"#,
            &mut ctx,
        );
        assert!(matches!(&events[0], CliEvent::Final { is_error: true, .. }));
    }

    #[test]
    fn gemini_cli_stream_json() {
        let (chunks, acts, resp) = collect(&[
            r#"{"type":"init","session_id":"s","model":"gemini"}"#,
            r#"{"type":"message","role":"user","content":"hi"}"#,
            r#"{"type":"tool_use","tool_name":"run_shell_command","tool_id":"a","parameters":{"command":"ls -la"}}"#,
            r#"{"type":"tool_result","tool_id":"a","status":"success","output":"..."}"#,
            r#"{"type":"message","role":"assistant","content":"Hel","delta":true}"#,
            r#"{"type":"message","role":"assistant","content":"lo","delta":true}"#,
            r#"{"type":"result","status":"success","stats":{"input_tokens":50,"output_tokens":2}}"#,
        ]);
        assert_eq!(chunks, "Hello");
        assert_eq!(resp.text, "Hello");
        assert_eq!(
            acts[0],
            ProviderActivity::ToolStart {
                tool: "run_shell_command".into(),
                detail: Some("ls -la".into()),
                summary: None,
            }
        );
        assert_eq!(
            acts[1],
            ProviderActivity::ToolEnd {
                ok: true,
                error: None
            }
        );
        assert_eq!(resp.usage.unwrap().prompt_tokens, 50);
    }

    #[test]
    fn opencode_json() {
        let (_, acts, resp) = collect(&[
            r#"{"type":"step_start","part":{}}"#,
            r#"{"type":"tool_use","part":{"tool":"read","state":{"status":"completed","input":{"filePath":"/r/a.md"}}}}"#,
            r#"{"type":"text","part":{"text":"Summary here"}}"#,
            r#"{"type":"step_finish","part":{"tokens":{"input":10,"output":4}}}"#,
        ]);
        assert_eq!(
            acts,
            vec![
                ProviderActivity::ToolStart {
                    tool: "read".into(),
                    detail: Some("/r/a.md".into()),
                    summary: None,
                },
                ProviderActivity::ToolEnd {
                    ok: true,
                    error: None
                },
            ]
        );
        assert_eq!(resp.text, "Summary here");
        assert_eq!(resp.usage.unwrap().output_tokens, 4);
    }

    #[test]
    fn unrecognised_output_falls_back_to_raw_text() {
        let (_, acts, resp) = collect(&["plain answer line 1", "line 2"]);
        assert!(acts.is_empty());
        assert_eq!(resp.text, "plain answer line 1\nline 2");
    }

    #[test]
    fn long_details_are_truncated() {
        let long = "x".repeat(400);
        let input = serde_json::json!({ "command": long });
        let d = summarize_tool_input(&input).unwrap();
        assert_eq!(d.chars().count(), 140);
        assert!(d.ends_with('…'));
    }

    #[tokio::test]
    async fn runs_a_real_process_and_reports_errors() {
        let mut ok = Command::new("sh");
        ok.arg("-c").arg(
            r#"echo '{"type":"assistant","message":{"content":[{"type":"tool_use","name":"Read","input":{"path":"a.txt"}}]}}'; echo '{"type":"result","result":"fine"}'"#,
        );
        let mut acts = Vec::new();
        let resp = run_cli_streaming(ok, "sh", &mut |_| {}, &mut |a| acts.push(a.clone()))
            .await
            .unwrap();
        assert_eq!(resp.text, "fine");
        assert_eq!(acts.len(), 1);

        let mut bad = Command::new("sh");
        bad.arg("-c").arg("echo boom >&2; exit 3");
        let err = run_cli_streaming(bad, "sh", &mut |_| {}, &mut |_| {})
            .await
            .unwrap_err();
        assert!(err.to_string().contains("boom"), "{err}");
    }
}
