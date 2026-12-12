//! Agent Client Protocol (ACP) client: JSON-RPC 2.0 over a CLI agent's stdio.
//!
//! Used for Antigravity (`agy acp`), Gemini CLI (`gemini --acp`) and OpenCode
//! (`opencode acp`) when the app can answer permission prompts. Unlike their print
//! modes, ACP sends `session/request_permission` to us instead of auto-denying, so the
//! same Allow / Deny card as Claude Code works for every CLI agent.
//!
//! One turn = spawn → `initialize` → `session/new` → (optional model switch) →
//! `session/prompt` → stream `session/update`s until the prompt returns → kill.

use std::collections::HashMap;
use std::path::Path;
use std::process::Stdio;

use anyhow::{Context, Result, bail};
use serde_json::{Value, json};
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::process::{ChildStdin, Command};

use super::cli_stream::{
    PermissionDecision, PermissionHandler, PermissionRequest, ProviderActivity, get_ci,
    summarize_tool_input,
};
use super::{LlmResponse, Usage};

/// How to start one ACP agent.
pub struct AcpCommand {
    /// shown in errors, e.g. "agy"
    pub label: &'static str,
    pub cmd: Command,
    /// model to select via `session/set_model` / the `model` config option, if offered
    pub model: Option<String>,
}

struct Writer {
    stdin: ChildStdin,
    next_id: u64,
}

impl Writer {
    async fn send(&mut self, msg: &Value) -> Result<()> {
        let mut line = msg.to_string();
        line.push('\n');
        self.stdin
            .write_all(line.as_bytes())
            .await
            .context("ส่งข้อความให้ agent ไม่ได้")?;
        self.stdin.flush().await.ok();
        Ok(())
    }

    async fn request(&mut self, method: &str, params: Value) -> Result<u64> {
        self.next_id += 1;
        let id = self.next_id;
        self.send(&json!({ "jsonrpc": "2.0", "id": id, "method": method, "params": params }))
            .await?;
        Ok(id)
    }

    async fn respond(&mut self, id: &Value, result: Value) -> Result<()> {
        self.send(&json!({ "jsonrpc": "2.0", "id": id, "result": result }))
            .await
    }

    async fn respond_error(&mut self, id: &Value, code: i64, message: &str) -> Result<()> {
        self.send(&json!({ "jsonrpc": "2.0", "id": id,
                           "error": { "code": code, "message": message } }))
            .await
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Phase {
    Initialize,
    NewSession,
    SetModel,
    Prompt,
}

/// Tool call info merged across `tool_call` / `tool_call_update`s.
#[derive(Default)]
struct ToolState {
    started: bool,
    finished: bool,
    merged: serde_json::Map<String, Value>,
}

/// Run one prompt through an ACP agent in `cwd`.
pub async fn run_acp_turn(
    mut spec: AcpCommand,
    cwd: &Path,
    prompt: &str,
    on_permission: PermissionHandler,
    on_chunk: &mut (dyn for<'a> FnMut(&'a str) + Send),
    on_activity: &mut (dyn for<'a> FnMut(&'a ProviderActivity) + Send),
) -> Result<LlmResponse> {
    let label = spec.label;
    spec.cmd
        .current_dir(cwd)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    let mut child = spec
        .cmd
        .spawn()
        .with_context(|| format!("รันคำสั่ง `{label}` ไม่ได้ — ตรวจสอบว่าติดตั้งแล้วและอยู่ใน PATH"))?;
    let mut w = Writer {
        stdin: child.stdin.take().context("ไม่มี stdin ของ agent")?,
        next_id: 0,
    };
    let stdout = child.stdout.take().context("ไม่มี stdout จาก agent")?;
    let mut stderr = child.stderr.take().context("ไม่มี stderr จาก agent")?;
    let stderr_task = tokio::spawn(async move {
        let mut buf = String::new();
        let _ = stderr.read_to_string(&mut buf).await;
        buf
    });

    let mut phase = Phase::Initialize;
    let mut waiting_for = w
        .request(
            "initialize",
            json!({
                "protocolVersion": 1,
                "clientCapabilities": {
                    "fs": { "readTextFile": false, "writeTextFile": false },
                    "terminal": false
                }
            }),
        )
        .await?;

    let mut session_id = String::new();
    let mut text = String::new();
    let mut usage: Option<Usage> = None;
    let mut tools: HashMap<String, ToolState> = HashMap::new();
    let mut lines = BufReader::new(stdout).lines();

    let outcome: Result<()> = async {
        while let Some(line) = lines
            .next_line()
            .await
            .context("อ่าน output ของ agent ไม่ได้")?
        {
            let Ok(msg) = serde_json::from_str::<Value>(line.trim()) else {
                continue; // log noise on stdout
            };
            let method = msg.get("method").and_then(Value::as_str);
            let id = msg.get("id");

            // --- requests from the agent ---
            if let (Some(method), Some(id)) = (method, id) {
                if method == "session/request_permission" {
                    let params = msg.get("params").cloned().unwrap_or(Value::Null);
                    let req = permission_request(id, &params);
                    let decision = on_permission(req).await;
                    let option = pick_option(&params, &decision);
                    let result = match option {
                        Some(option_id) => {
                            json!({ "outcome": { "outcome": "selected", "optionId": option_id } })
                        }
                        None => json!({ "outcome": { "outcome": "cancelled" } }),
                    };
                    w.respond(id, result).await?;
                } else {
                    w.respond_error(id, -32601, "not supported by omegaZ")
                        .await?;
                }
                continue;
            }

            // --- notifications ---
            if method == Some("session/update") {
                let update = msg
                    .pointer("/params/update")
                    .cloned()
                    .unwrap_or(Value::Null);
                handle_update(&update, &mut text, &mut tools, on_chunk, on_activity);
                continue;
            }

            // --- responses to our requests ---
            let Some(resp_id) = id.and_then(Value::as_u64) else {
                continue;
            };
            if resp_id != waiting_for {
                continue;
            }
            if let Some(err) = msg.get("error") {
                // a failed model switch isn't fatal
                if phase == Phase::SetModel {
                    waiting_for = send_prompt(&mut w, &session_id, prompt).await?;
                    phase = Phase::Prompt;
                    continue;
                }
                let message = err
                    .get("message")
                    .and_then(Value::as_str)
                    .unwrap_or("unknown error");
                bail!("`{label}` ({}) error: {message}", phase_name(phase));
            }
            let result = msg.get("result").cloned().unwrap_or(Value::Null);
            match phase {
                Phase::Initialize => {
                    waiting_for = w
                        .request(
                            "session/new",
                            json!({ "cwd": cwd.to_string_lossy(), "mcpServers": [] }),
                        )
                        .await?;
                    phase = Phase::NewSession;
                }
                Phase::NewSession => {
                    session_id = result
                        .get("sessionId")
                        .and_then(Value::as_str)
                        .context("agent ไม่ได้ส่ง sessionId กลับมา")?
                        .to_string();
                    match model_switch(&result, &session_id, spec.model.as_deref()) {
                        Some((method, params)) => {
                            waiting_for = w.request(method, params).await?;
                            phase = Phase::SetModel;
                        }
                        None => {
                            waiting_for = send_prompt(&mut w, &session_id, prompt).await?;
                            phase = Phase::Prompt;
                        }
                    }
                }
                Phase::SetModel => {
                    waiting_for = send_prompt(&mut w, &session_id, prompt).await?;
                    phase = Phase::Prompt;
                }
                Phase::Prompt => {
                    usage = result.get("usage").and_then(parse_acp_usage);
                    if result.get("stopReason").and_then(Value::as_str) == Some("refusal")
                        && text.is_empty()
                    {
                        bail!("`{label}` ปฏิเสธคำขอนี้");
                    }
                    return Ok(());
                }
            }
        }
        bail!("`{label}` ปิดการเชื่อมต่อก่อนตอบเสร็จ")
    }
    .await;

    // ACP servers keep running between prompts: end this one
    drop(w);
    let _ = child.start_kill();
    let _ = child.wait().await;
    let stderr_text = stderr_task.await.unwrap_or_default();

    if let Err(e) = outcome {
        let tail: String = stderr_text
            .lines()
            .rev()
            .filter(|l| !l.trim().is_empty())
            .take(3)
            .collect::<Vec<_>>()
            .into_iter()
            .rev()
            .collect::<Vec<_>>()
            .join("\n");
        if tail.is_empty() {
            return Err(e);
        }
        return Err(e.context(tail));
    }
    // close any tool still marked running
    let still_open = tools.values().filter(|t| t.started && !t.finished).count();
    for _ in 0..still_open {
        on_activity(&ProviderActivity::ToolEnd {
            ok: true,
            error: None,
        });
    }
    Ok(LlmResponse { text, usage })
}

fn phase_name(phase: Phase) -> &'static str {
    match phase {
        Phase::Initialize => "initialize",
        Phase::NewSession => "session/new",
        Phase::SetModel => "set model",
        Phase::Prompt => "prompt",
    }
}

async fn send_prompt(w: &mut Writer, session_id: &str, prompt: &str) -> Result<u64> {
    w.request(
        "session/prompt",
        json!({ "sessionId": session_id, "prompt": [{ "type": "text", "text": prompt }] }),
    )
    .await
}

/// `session/set_model` when the agent lists models (agy), or the `model` config option
/// (OpenCode). None when no model was asked for or the agent doesn't offer it.
fn model_switch(
    new_session: &Value,
    session_id: &str,
    model: Option<&str>,
) -> Option<(&'static str, Value)> {
    let model = model
        .map(str::trim)
        .filter(|m| !m.is_empty() && *m != "auto")?;
    if let Some(list) = new_session
        .pointer("/models/availableModels")
        .and_then(Value::as_array)
        && list
            .iter()
            .any(|m| m.get("modelId").and_then(Value::as_str) == Some(model))
    {
        return Some((
            "session/set_model",
            json!({ "sessionId": session_id, "modelId": model }),
        ));
    }
    let options = new_session.get("configOptions").and_then(Value::as_array)?;
    let opt = options
        .iter()
        .find(|o| o.get("id").and_then(Value::as_str) == Some("model"))?;
    let offered = opt
        .get("options")
        .and_then(Value::as_array)
        .is_some_and(|list| {
            list.iter()
                .any(|o| o.get("value").and_then(Value::as_str) == Some(model))
        });
    offered.then(|| {
        (
            "session/set_config_option",
            json!({ "sessionId": session_id, "configId": "model", "value": model }),
        )
    })
}

fn parse_acp_usage(v: &Value) -> Option<Usage> {
    let n = |k: &str| {
        v.get(k)
            .and_then(Value::as_u64)
            .unwrap_or(0)
            .min(u32::MAX as u64) as u32
    };
    let prompt_tokens = n("inputTokens");
    let output_tokens = n("outputTokens");
    if prompt_tokens == 0 && output_tokens == 0 {
        return None;
    }
    Some(Usage {
        prompt_tokens,
        output_tokens,
        cached_tokens: n("cachedReadTokens"),
    })
}

fn handle_update(
    update: &Value,
    text: &mut String,
    tools: &mut HashMap<String, ToolState>,
    on_chunk: &mut (dyn for<'a> FnMut(&'a str) + Send),
    on_activity: &mut (dyn for<'a> FnMut(&'a ProviderActivity) + Send),
) {
    match update.get("sessionUpdate").and_then(Value::as_str) {
        Some("agent_message_chunk") => {
            if let Some(t) = update.pointer("/content/text").and_then(Value::as_str) {
                on_chunk(t);
                text.push_str(t);
            }
        }
        Some("tool_call") | Some("tool_call_update") => {
            let Some(id) = update.get("toolCallId").and_then(Value::as_str) else {
                return;
            };
            let state = tools.entry(id.to_string()).or_default();
            if let Some(obj) = update.as_object() {
                for (k, v) in obj {
                    let empty = v.is_null()
                        || v.as_object().is_some_and(|o| o.is_empty())
                        || v.as_array().is_some_and(|a| a.is_empty());
                    if !empty {
                        state.merged.insert(k.clone(), v.clone());
                    }
                }
            }
            let status = update.get("status").and_then(Value::as_str).unwrap_or("");
            let done = matches!(status, "completed" | "failed");
            if !state.started && (status == "in_progress" || done) {
                state.started = true;
                let merged = Value::Object(state.merged.clone());
                on_activity(&ProviderActivity::ToolStart {
                    tool: tool_display_name(&merged),
                    detail: tool_target(&merged),
                    summary: None,
                });
            }
            if done && state.started && !state.finished {
                state.finished = true;
                let ok = status == "completed";
                let error = (!ok).then(|| failure_text(update)).flatten();
                on_activity(&ProviderActivity::ToolEnd { ok, error });
            }
        }
        _ => {}
    }
}

fn failure_text(update: &Value) -> Option<String> {
    update
        .get("content")
        .and_then(Value::as_array)
        .and_then(|items| {
            items.iter().find_map(|c| {
                c.pointer("/content/text")
                    .and_then(Value::as_str)
                    .map(str::to_string)
            })
        })
}

/// Name for the activity log: the agent's own tool name (`write_file`) when given.
fn tool_display_name(tc: &Value) -> String {
    tc.get("name")
        .and_then(Value::as_str)
        .map(str::to_string)
        .or_else(|| tc.get("title").and_then(Value::as_str).map(str::to_string))
        .unwrap_or_else(|| "tool".to_string())
}

fn first_location(tc: &Value) -> Option<String> {
    tc.get("locations")
        .and_then(Value::as_array)
        .and_then(|l| l.first())
        .and_then(|l| l.get("path"))
        .and_then(Value::as_str)
        .map(str::to_string)
}

fn shell_command(tc: &Value) -> Option<String> {
    let raw = tc.get("rawInput").cloned().unwrap_or(Value::Null);
    get_ci(&raw, &["command", "commandline", "command_line", "cmd"])
}

fn tool_target(tc: &Value) -> Option<String> {
    if tc.get("kind").and_then(Value::as_str) == Some("execute")
        && let Some(cmd) = shell_command(tc)
    {
        return Some(cmd);
    }
    first_location(tc)
        .or_else(|| summarize_tool_input(tc.get("rawInput").unwrap_or(&Value::Null)))
        .or_else(|| tc.get("title").and_then(Value::as_str).map(str::to_string))
}

/// ACP's `toolCall` → our [`PermissionRequest`], shaped like Claude Code's tools so the
/// same card previews it (Write / Edit diff, Bash command) and the same rules apply.
fn permission_request(id: &Value, params: &Value) -> PermissionRequest {
    let tc = params.get("toolCall").cloned().unwrap_or(Value::Null);
    let kind = tc.get("kind").and_then(Value::as_str).unwrap_or("other");
    let diff = tc
        .get("content")
        .and_then(Value::as_array)
        .and_then(|c| {
            c.iter()
                .find(|x| x.get("type").and_then(Value::as_str) == Some("diff"))
        })
        .cloned();
    let path = diff
        .as_ref()
        .and_then(|d| d.get("path").and_then(Value::as_str).map(str::to_string))
        .or_else(|| first_location(&tc));

    let (tool, input) = match (kind, &diff) {
        ("edit", Some(d)) | ("delete", Some(d)) | ("move", Some(d)) => {
            let old = d.get("oldText").and_then(Value::as_str);
            let new = d.get("newText").and_then(Value::as_str).unwrap_or("");
            match old {
                Some(old) => (
                    "Edit".to_string(),
                    json!({ "file_path": path, "old_string": old, "new_string": new }),
                ),
                None => (
                    "Write".to_string(),
                    json!({ "file_path": path, "content": new }),
                ),
            }
        }
        ("edit", None) => ("Edit".to_string(), json!({ "file_path": path })),
        ("execute", _) => (
            "Bash".to_string(),
            json!({ "command": shell_command(&tc)
                .or_else(|| tc.get("title").and_then(Value::as_str).map(str::to_string)) }),
        ),
        ("fetch", _) => (
            "WebFetch".to_string(),
            tc.get("rawInput").cloned().unwrap_or(json!({})),
        ),
        _ => (
            tool_display_name(&tc),
            tc.get("rawInput").cloned().unwrap_or(json!({})),
        ),
    };

    let id = match id {
        Value::String(s) => s.clone(),
        other => other.to_string(),
    };
    PermissionRequest {
        id,
        detail: if tool == "Bash" {
            input
                .get("command")
                .and_then(Value::as_str)
                .map(str::to_string)
        } else {
            path.clone().or_else(|| tool_target(&tc))
        },
        description: tc
            .get("title")
            .and_then(Value::as_str)
            .filter(|t| Some(*t) != path.as_deref())
            .map(str::to_string),
        tool,
        input,
    }
}

/// The agent's option matching our decision (allow once / reject once preferred).
fn pick_option(params: &Value, decision: &PermissionDecision) -> Option<String> {
    let options = params.get("options").and_then(Value::as_array)?;
    let wanted: &[&str] = match decision {
        PermissionDecision::Allow => &["allow_once", "allow_always"],
        PermissionDecision::Deny(_) => &["reject_once", "reject_always"],
    };
    wanted.iter().find_map(|kind| {
        options
            .iter()
            .find(|o| o.get("kind").and_then(Value::as_str) == Some(kind))
            .and_then(|o| o.get("optionId").and_then(Value::as_str))
            .map(str::to_string)
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::{Arc, Mutex};

    #[test]
    fn maps_agy_write_permission_to_a_write_card() {
        let params: Value = serde_json::from_str(r#"{"sessionId":"s","toolCall":{"toolCallId":"c1","name":"write_file","kind":"edit","title":"File hello.txt","locations":[{"path":"/w/hello.txt"}],"rawInput":{"Content":"hi","Path":"/w/hello.txt"},"content":[{"type":"diff","path":"/w/hello.txt","newText":"hi"}]},"options":[{"optionId":"allow","name":"Allow","kind":"allow_once"},{"optionId":"deny","name":"Deny","kind":"reject_once"}]}"#).unwrap();
        let req = permission_request(&json!("1"), &params);
        assert_eq!(req.id, "1");
        assert_eq!(req.tool, "Write");
        assert_eq!(req.detail.as_deref(), Some("/w/hello.txt"));
        assert_eq!(req.input["file_path"], "/w/hello.txt");
        assert_eq!(req.input["content"], "hi");
        assert_eq!(
            pick_option(&params, &PermissionDecision::Allow).as_deref(),
            Some("allow")
        );
        assert_eq!(
            pick_option(&params, &PermissionDecision::Deny("no".into())).as_deref(),
            Some("deny")
        );
    }

    #[test]
    fn maps_edits_and_commands() {
        let edit: Value = serde_json::from_str(r#"{"toolCall":{"kind":"edit","content":[{"type":"diff","path":"/w/a.rs","oldText":"a","newText":"b"}]},"options":[{"optionId":"once","kind":"allow_once"},{"optionId":"always","kind":"allow_always"},{"optionId":"reject","kind":"reject_once"}]}"#).unwrap();
        let req = permission_request(&json!(0), &edit);
        assert_eq!((req.id.as_str(), req.tool.as_str()), ("0", "Edit"));
        assert_eq!(req.input["old_string"], "a");
        assert_eq!(
            pick_option(&edit, &PermissionDecision::Allow).as_deref(),
            Some("once")
        );

        let bash: Value = serde_json::from_str(r#"{"toolCall":{"kind":"execute","title":"Run tests","rawInput":{"CommandLine":"cargo test"}},"options":[]}"#).unwrap();
        let req = permission_request(&json!(2), &bash);
        assert_eq!(req.tool, "Bash");
        assert_eq!(req.input["command"], "cargo test");
        assert_eq!(req.detail.as_deref(), Some("cargo test"));
        assert_eq!(pick_option(&bash, &PermissionDecision::Allow), None);
    }

    #[test]
    fn picks_model_switch_method() {
        let agy = json!({"models": {"availableModels": [{"modelId": "gemini-4-neon-high"}]}});
        assert_eq!(
            model_switch(&agy, "s", Some("gemini-4-neon-high"))
                .unwrap()
                .0,
            "session/set_model"
        );
        assert!(model_switch(&agy, "s", Some("unknown")).is_none());
        assert!(model_switch(&agy, "s", Some("auto")).is_none());
        let oc = json!({"configOptions": [{"id": "model", "options": [{"value": "a/b"}]}]});
        assert_eq!(
            model_switch(&oc, "s", Some("a/b")).unwrap().0,
            "session/set_config_option"
        );
    }

    /// A fake ACP agent (sh script) asking permission once, then answering with the result.
    #[cfg(unix)]
    #[tokio::test]
    async fn full_turn_against_a_fake_agent() {
        let script = r#"
read -r init
printf '{"jsonrpc":"2.0","id":1,"result":{"protocolVersion":1}}\n'
read -r new
printf '{"jsonrpc":"2.0","id":2,"result":{"sessionId":"s1"}}\n'
read -r prompt
printf '{"jsonrpc":"2.0","method":"session/update","params":{"sessionId":"s1","update":{"sessionUpdate":"tool_call","toolCallId":"t1","name":"write_file","kind":"edit","status":"pending","locations":[{"path":"/w/x.txt"}]}}}\n'
printf '{"jsonrpc":"2.0","id":"p1","method":"session/request_permission","params":{"sessionId":"s1","toolCall":{"toolCallId":"t1","kind":"edit","content":[{"type":"diff","path":"/w/x.txt","newText":"hi"}]},"options":[{"optionId":"yes","kind":"allow_once"},{"optionId":"no","kind":"reject_once"}]}}\n'
read -r answer
case "$answer" in *'"optionId":"yes"'*) word=ALLOWED;; *) word=DENIED;; esac
printf '{"jsonrpc":"2.0","method":"session/update","params":{"sessionId":"s1","update":{"sessionUpdate":"tool_call_update","toolCallId":"t1","status":"completed"}}}\n'
printf '{"jsonrpc":"2.0","method":"session/update","params":{"sessionId":"s1","update":{"sessionUpdate":"agent_message_chunk","content":{"type":"text","text":"%s"}}}}\n' "$word"
printf '{"jsonrpc":"2.0","id":3,"result":{"stopReason":"end_turn","usage":{"inputTokens":10,"outputTokens":2,"cachedReadTokens":4}}}\n'
cat > /dev/null
"#;
        for (decision, expected) in [
            (PermissionDecision::Allow, "ALLOWED"),
            (PermissionDecision::Deny("no".into()), "DENIED"),
        ] {
            let mut cmd = Command::new("sh");
            cmd.arg("-c").arg(script);
            let asked = Arc::new(Mutex::new(Vec::new()));
            let asked2 = asked.clone();
            let handler: PermissionHandler = Arc::new(move |req: PermissionRequest| {
                asked2.lock().unwrap().push(req.tool.clone());
                let d = decision.clone();
                Box::pin(async move { d })
            });
            let mut activity = Vec::new();
            let resp = tokio::time::timeout(
                std::time::Duration::from_secs(10),
                run_acp_turn(
                    AcpCommand {
                        label: "fake",
                        cmd,
                        model: None,
                    },
                    &std::env::temp_dir(),
                    "hello",
                    handler,
                    &mut |_| {},
                    &mut |a| activity.push(format!("{a:?}")),
                ),
            )
            .await
            .expect("must not hang")
            .expect("turn ok");
            assert_eq!(resp.text, expected);
            assert_eq!(resp.usage.as_ref().map(|u| u.prompt_tokens), Some(10));
            assert_eq!(asked.lock().unwrap().as_slice(), &["Write".to_string()]);
            assert_eq!(activity.len(), 2, "start + end: {activity:?}");
        }
    }

    /// Live check against a real agent: `OMEGAZ_ACP_LIVE=agy cargo test -- --ignored live_acp`
    #[tokio::test]
    #[ignore]
    async fn live_acp_turn() {
        let Ok(which) = std::env::var("OMEGAZ_ACP_LIVE") else {
            return;
        };
        let dir = std::path::PathBuf::from(std::env::var("OMEGAZ_ACP_DIR").unwrap());
        let mut cmd = Command::new(&which);
        cmd.arg("acp");
        let asked = Arc::new(Mutex::new(Vec::new()));
        let asked2 = asked.clone();
        let handler: PermissionHandler = Arc::new(move |req: PermissionRequest| {
            asked2
                .lock()
                .unwrap()
                .push(format!("{} {:?} {}", req.tool, req.detail, req.input));
            Box::pin(async { PermissionDecision::Allow })
        });
        let mut activity = Vec::new();
        let resp = run_acp_turn(
            AcpCommand { label: "live", cmd, model: None },
            &dir,
            "Create a file named hello.txt in the current directory containing exactly: hi. Then reply DONE.",
            handler,
            &mut |_| {},
            &mut |a| activity.push(format!("{a:?}")),
        )
        .await
        .expect("turn");
        println!(
            "TEXT {:?}\nUSAGE {:?}\nASKED {:?}\nACTIVITY {:?}",
            resp.text,
            resp.usage,
            asked.lock().unwrap(),
            activity
        );
    }
}
