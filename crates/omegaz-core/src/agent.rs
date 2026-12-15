use std::collections::HashMap;
use std::time::Instant;

use anyhow::Result;
use serde::{Deserialize, Serialize};

use crate::llm::{LlmProvider, Message, ProviderActivity, Role, Usage};
use crate::mods::ModToolSpec;
use crate::tools::{ToolCall, ToolRegistry, parse_tool_call};

/// การตั้งค่าสำหรับ Agent Tool-Calling Loop
#[derive(Debug, Clone)]
pub struct AgentConfig {
    pub max_steps: usize,
    /// Loop guard: the same tool with the same input may run this many times in one turn;
    /// further identical calls are blocked and the model is told to change approach.
    pub max_repeated_calls: usize,
    /// Output budget: a tool result longer than this (in chars) is cut to its head and
    /// tail before it goes back into the conversation, so one noisy command can't flood
    /// the context. The UI still gets the full output.
    pub max_tool_output_chars: usize,
}

impl Default for AgentConfig {
    fn default() -> Self {
        Self {
            max_steps: 4,
            max_repeated_calls: 2,
            max_tool_output_chars: 8_000,
        }
    }
}

/// Fits a tool result into `limit` chars for the model: keeps the first 25% and the last
/// 75% (errors and summaries are usually at the end) and says how many lines were cut.
/// Failed runs get labelled stdout / stderr sections, both inside the same budget.
pub fn truncate_tool_output(stdout: &str, stderr: &str, success: bool, limit: usize) -> String {
    let body = if success {
        stdout.trim().to_string()
    } else {
        format!(
            "exit_ok=false\nstdout:\n{}\nstderr:\n{}",
            stdout.trim(),
            stderr.trim()
        )
    };
    truncate_middle(&body, limit)
}

/// Cuts the middle out of `text` so it fits in `limit` chars (head 25%, tail 75%),
/// on char boundaries, with a marker saying how many lines were dropped.
pub fn truncate_middle(text: &str, limit: usize) -> String {
    let total = text.chars().count();
    if total <= limit || limit == 0 {
        return text.to_string();
    }
    let head_len = limit / 4;
    let tail_len = limit - head_len;
    let head: String = text.chars().take(head_len).collect();
    let tail: String = text.chars().skip(total - tail_len).collect();
    let cut: String = text
        .chars()
        .skip(head_len)
        .take(total - head_len - tail_len)
        .collect();
    let cut_lines = cut.lines().count().max(1);
    format!(
        "{head}\n[... {cut_lines} lines ({} chars) truncated: output over the {limit}-char budget ...]\n{tail}",
        total - head_len - tail_len
    )
}

/// บันทึกรายละเอียดการเรียก tool แต่ละขั้นใน Agent Loop
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AgentStep {
    pub step_index: usize,
    pub tool_name: String,
    pub command: String,
    pub input: String,
    pub stdout: String,
    pub stderr: String,
    pub success: bool,
    pub duration_ms: u64,
    pub status: String,
}

/// ผลลัพธ์หลังจบ 1 เทิร์นของ Agent Loop
#[derive(Debug, Clone)]
pub struct AgentTurnResult {
    pub final_text: String,
    pub steps_taken: usize,
    pub tools_used: Vec<String>,
    pub steps: Vec<AgentStep>,
    pub usage: Option<Usage>,
}

/// รัน Agent Loop สูงสุด `config.max_steps` รอบ:
/// เรียก LLM -> ถ้าพบ `<tool_call>` จะขออนุมัติ (ถ้าจำเป็น) -> รัน tool -> ส่ง `<tool_result>` กลับเข้า history
pub async fn run_agent_turn<F>(
    provider: &dyn LlmProvider,
    system_prompt: &str,
    history: &mut Vec<Message>,
    registry: &ToolRegistry,
    config: &AgentConfig,
    approve: F,
) -> Result<AgentTurnResult>
where
    F: FnMut(&ModToolSpec, &ToolCall) -> bool,
{
    run_agent_turn_streaming(
        provider,
        system_prompt,
        history,
        registry,
        config,
        approve,
        |_| {},
        |_| {},
    )
    .await
}

/// รัน Agent Loop แบบ streaming พร้อม emit chunk จาก LLM และบันทึก `AgentStep` ทีละขั้น
#[allow(clippy::too_many_arguments)]
pub async fn run_agent_turn_streaming<F, C, S>(
    provider: &dyn LlmProvider,
    system_prompt: &str,
    history: &mut Vec<Message>,
    registry: &ToolRegistry,
    config: &AgentConfig,
    approve: F,
    on_chunk: C,
    on_step: S,
) -> Result<AgentTurnResult>
where
    F: FnMut(&ModToolSpec, &ToolCall) -> bool,
    C: FnMut(&str) + Send,
    S: FnMut(&AgentStep),
{
    run_agent_turn_observed(
        provider,
        system_prompt,
        history,
        registry,
        config,
        approve,
        on_chunk,
        on_step,
        |_| {},
    )
    .await
}

/// Like [`run_agent_turn_streaming`], and also forwards what an agentic provider (a CLI
/// such as Claude Code) is doing inside its own turn: files it reads, commands it runs.
#[allow(clippy::too_many_arguments)]
pub async fn run_agent_turn_observed<F, C, S, A>(
    provider: &dyn LlmProvider,
    system_prompt: &str,
    history: &mut Vec<Message>,
    registry: &ToolRegistry,
    config: &AgentConfig,
    mut approve: F,
    mut on_chunk: C,
    mut on_step: S,
    mut on_activity: A,
) -> Result<AgentTurnResult>
where
    F: FnMut(&ModToolSpec, &ToolCall) -> bool,
    C: FnMut(&str) + Send,
    S: FnMut(&AgentStep),
    A: FnMut(&ProviderActivity) + Send,
{
    let effective_system = if registry.is_empty() {
        system_prompt.to_string()
    } else {
        let tool_schema = registry.render_tool_schema_prompt();
        if system_prompt.trim().is_empty() {
            tool_schema
        } else {
            format!("{}\n\n{}", system_prompt.trim_end(), tool_schema)
        }
    };

    let max_steps = config.max_steps.max(1);
    // loop guard: how often each (tool, input) pair ran in this turn
    let mut call_counts: HashMap<(String, String), usize> = HashMap::new();
    let mut tools_used = Vec::new();
    let mut steps = Vec::new();
    let mut last_text = String::new();
    let mut steps_taken = 0;
    let mut total_usage: Option<Usage> = None;

    for step in 1..=max_steps {
        steps_taken = step;
        let reply = provider
            .chat_stream_observed(&effective_system, history, &mut on_chunk, &mut on_activity)
            .await?;
        last_text = reply.text.clone();

        if let Some(u) = reply.usage {
            match &mut total_usage {
                Some(acc) => {
                    acc.prompt_tokens = acc.prompt_tokens.saturating_add(u.prompt_tokens);
                    acc.output_tokens = acc.output_tokens.saturating_add(u.output_tokens);
                    acc.cached_tokens = acc.cached_tokens.saturating_add(u.cached_tokens);
                }
                None => total_usage = Some(u),
            }
        }

        if let Some(call) = parse_tool_call(&reply.text) {
            history.push(Message {
                images: Vec::new(),
                role: Role::Assistant,
                content: reply.text,
            });

            let Some(spec) = registry.find(&call.name) else {
                let err_msg = format!("Unknown tool '{}'", call.name);
                let agent_step = AgentStep {
                    step_index: step,
                    tool_name: call.name.clone(),
                    command: String::new(),
                    input: call.input.clone(),
                    stdout: String::new(),
                    stderr: err_msg.clone(),
                    success: false,
                    duration_ms: 0,
                    status: "unknown".to_string(),
                };
                on_step(&agent_step);
                steps.push(agent_step);

                history.push(Message {
                    images: Vec::new(),
                    role: Role::User,
                    content: format!(
                        "<tool_result name=\"{}\" status=\"error\">{}</tool_result>",
                        call.name, err_msg
                    ),
                });
                continue;
            };

            let command_str = if spec.args.is_empty() {
                spec.command.clone()
            } else {
                format!("{} {}", spec.command, spec.args.join(" "))
            };

            let seen = call_counts
                .entry((call.name.clone(), call.input.clone()))
                .or_insert(0);
            *seen += 1;
            if *seen > config.max_repeated_calls.max(1) {
                let msg = format!(
                    "Blocked: '{}' was already called {} times with this exact input in this turn. \
                     Running it again would give the same result. Use what you have, try a \
                     different input or tool, or give your final answer.",
                    call.name,
                    *seen - 1
                );
                let agent_step = AgentStep {
                    step_index: step,
                    tool_name: call.name.clone(),
                    command: command_str,
                    input: call.input.clone(),
                    stdout: String::new(),
                    stderr: msg.clone(),
                    success: false,
                    duration_ms: 0,
                    status: "repeated".to_string(),
                };
                on_step(&agent_step);
                steps.push(agent_step);
                history.push(Message {
                    images: Vec::new(),
                    role: Role::User,
                    content: format!(
                        "<tool_result name=\"{}\" status=\"blocked\">{}</tool_result>",
                        call.name, msg
                    ),
                });
                continue;
            }

            if spec.require_approval && !approve(spec, &call) {
                let denied_msg = format!("User denied execution of tool '{}'", call.name);
                let agent_step = AgentStep {
                    step_index: step,
                    tool_name: call.name.clone(),
                    command: command_str,
                    input: call.input.clone(),
                    stdout: String::new(),
                    stderr: denied_msg.clone(),
                    success: false,
                    duration_ms: 0,
                    status: "denied".to_string(),
                };
                on_step(&agent_step);
                steps.push(agent_step);

                history.push(Message {
                    images: Vec::new(),
                    role: Role::User,
                    content: format!(
                        "<tool_result name=\"{}\" status=\"denied\">{}</tool_result>",
                        call.name, denied_msg
                    ),
                });
                continue;
            }

            let started = Instant::now();
            match registry.execute(&call).await {
                Ok(output) => {
                    let duration_ms = started.elapsed().as_millis() as u64;
                    tools_used.push(call.name.clone());
                    let status = if output.success { "ok" } else { "error" };
                    let agent_step = AgentStep {
                        step_index: step,
                        tool_name: call.name.clone(),
                        command: command_str,
                        input: call.input.clone(),
                        stdout: output.stdout.clone(),
                        stderr: output.stderr.clone(),
                        success: output.success,
                        duration_ms,
                        status: status.to_string(),
                    };
                    on_step(&agent_step);
                    steps.push(agent_step);

                    let body = truncate_tool_output(
                        &output.stdout,
                        &output.stderr,
                        output.success,
                        config.max_tool_output_chars,
                    );
                    history.push(Message {
                        images: Vec::new(),
                        role: Role::User,
                        content: format!(
                            "<tool_result name=\"{}\">{}</tool_result>",
                            call.name, body
                        ),
                    });
                }
                Err(err) => {
                    let duration_ms = started.elapsed().as_millis() as u64;
                    let err_str = err.to_string();
                    let agent_step = AgentStep {
                        step_index: step,
                        tool_name: call.name.clone(),
                        command: command_str,
                        input: call.input.clone(),
                        stdout: String::new(),
                        stderr: err_str.clone(),
                        success: false,
                        duration_ms,
                        status: "error".to_string(),
                    };
                    on_step(&agent_step);
                    steps.push(agent_step);

                    history.push(Message {
                        images: Vec::new(),
                        role: Role::User,
                        content: format!(
                            "<tool_result name=\"{}\" status=\"error\">{}</tool_result>",
                            call.name, err_str
                        ),
                    });
                }
            }
        } else {
            history.push(Message {
                images: Vec::new(),
                role: Role::Assistant,
                content: reply.text.clone(),
            });
            return Ok(AgentTurnResult {
                final_text: reply.text,
                steps_taken,
                tools_used,
                steps,
                usage: total_usage,
            });
        }
    }

    Ok(AgentTurnResult {
        final_text: last_text,
        steps_taken,
        tools_used,
        steps,
        usage: total_usage,
    })
}

#[cfg(test)]
mod tests {
    use std::collections::VecDeque;
    use std::sync::Mutex;

    use async_trait::async_trait;

    use super::*;
    use crate::llm::LlmResponse;

    struct MockProvider {
        replies: Mutex<VecDeque<String>>,
        seen_histories: Mutex<Vec<Vec<Message>>>,
    }

    impl MockProvider {
        fn new(replies: Vec<&str>) -> Self {
            Self {
                replies: Mutex::new(replies.into_iter().map(String::from).collect()),
                seen_histories: Mutex::new(Vec::new()),
            }
        }
    }

    #[async_trait]
    impl LlmProvider for MockProvider {
        async fn chat(&self, _system_prompt: &str, messages: &[Message]) -> Result<LlmResponse> {
            self.seen_histories.lock().unwrap().push(messages.to_vec());
            let next = self
                .replies
                .lock()
                .unwrap()
                .pop_front()
                .unwrap_or_else(|| "fallback".to_string());
            Ok(LlmResponse {
                text: next,
                usage: None,
            })
        }
    }

    #[tokio::test]
    async fn two_step_tool_call_loop_executes_tool_and_returns_final_answer() {
        let provider = MockProvider::new(vec![
            "<tool_call>{\"name\":\"say_hi\",\"input\":\"\"}</tool_call>",
            "Final answer after seeing tool output.",
        ]);

        let registry = ToolRegistry::new(vec![ModToolSpec {
            name: "say_hi".to_string(),
            description: "Print a greeting".to_string(),
            command: "echo".to_string(),
            args: vec!["hello_from_tool".to_string()],
            require_approval: false,
        }]);

        let mut history = vec![Message {
            images: Vec::new(),
            role: Role::User,
            content: "Please run say_hi".to_string(),
        }];

        let result = run_agent_turn(
            &provider,
            "You are a helpful assistant.",
            &mut history,
            &registry,
            &AgentConfig::default(),
            |_, _| panic!("auto-approved tool should not invoke approve callback"),
        )
        .await
        .expect("agent turn should succeed");

        assert_eq!(result.final_text, "Final answer after seeing tool output.");
        assert_eq!(result.steps_taken, 2);
        assert_eq!(result.tools_used, vec!["say_hi".to_string()]);

        let seen = provider.seen_histories.lock().unwrap();
        assert_eq!(seen.len(), 2);
        let tool_feedback = &seen[1]
            .last()
            .expect("second step must have tool result")
            .content;
        assert!(tool_feedback.contains("<tool_result name=\"say_hi\">"));
        assert!(tool_feedback.contains("hello_from_tool"));
    }

    #[tokio::test]
    async fn approval_denial_blocks_tool_execution() {
        let provider = MockProvider::new(vec![
            "<tool_call>{\"name\":\"danger_op\",\"input\":\"\"}</tool_call>",
            "Okay, I did not run the command.",
        ]);

        let registry = ToolRegistry::new(vec![ModToolSpec {
            name: "danger_op".to_string(),
            description: "Requires approval".to_string(),
            command: "echo".to_string(),
            args: vec!["should_never_appear".to_string()],
            require_approval: true,
        }]);

        let mut history = vec![Message {
            images: Vec::new(),
            role: Role::User,
            content: "Run danger_op".to_string(),
        }];

        let mut approval_asked = false;
        let result = run_agent_turn(
            &provider,
            "You are a helpful assistant.",
            &mut history,
            &registry,
            &AgentConfig::default(),
            |spec, call| {
                approval_asked = true;
                assert_eq!(spec.name, "danger_op");
                assert_eq!(call.name, "danger_op");
                false
            },
        )
        .await
        .expect("agent turn should succeed even when denied");

        assert!(approval_asked);
        assert!(result.tools_used.is_empty());
        assert_eq!(result.steps_taken, 2);
        assert_eq!(result.final_text, "Okay, I did not run the command.");

        let seen = provider.seen_histories.lock().unwrap();
        let denial_feedback = &seen[1]
            .last()
            .expect("second step must have denial")
            .content;
        assert!(denial_feedback.contains("denied"));
        assert!(!denial_feedback.contains("should_never_appear"));
        assert_eq!(result.steps.len(), 1);
        assert_eq!(result.steps[0].status, "denied");
        assert!(!result.steps[0].success);
    }

    #[test]
    fn truncate_middle_keeps_head_and_tail_and_reports_the_cut() {
        let short = "fits";
        assert_eq!(truncate_middle(short, 100), short);

        let text: String = (0..1000).map(|i| format!("line {i}\n")).collect();
        let out = truncate_middle(&text, 400);
        assert!(out.starts_with("line 0\n"), "head kept");
        assert!(out.trim_end().ends_with("line 999"), "tail kept");
        assert!(out.contains("lines ("), "cut is reported");
        // budget plus the marker line, nothing more
        assert!(out.chars().count() < 400 + 120);
        // the tail gets three times the head's share
        let marker = out.find("[...").unwrap();
        let after = out.len() - out[marker..].find(']').unwrap() - marker;
        assert!(after > marker * 2);
    }

    #[test]
    fn truncate_middle_respects_char_boundaries() {
        let thai = "ก".repeat(5000);
        let out = truncate_middle(&thai, 100);
        assert!(out.contains("truncated"));
        assert!(out.starts_with('ก') && out.ends_with('ก'));
    }

    #[test]
    fn failed_tool_output_keeps_both_sections_labelled() {
        let out = truncate_tool_output("partial", "boom", false, 8_000);
        assert!(out.contains("exit_ok=false"));
        assert!(out.contains("stdout:\npartial"));
        assert!(out.contains("stderr:\nboom"));
    }

    #[tokio::test]
    async fn loop_guard_blocks_identical_calls_past_the_limit() {
        let call = "<tool_call>{\"name\":\"say_hi\",\"input\":\"same\"}</tool_call>";
        let provider = MockProvider::new(vec![call, call, call, "Giving up on the tool."]);
        let registry = ToolRegistry::new(vec![ModToolSpec {
            name: "say_hi".to_string(),
            description: "Print a greeting".to_string(),
            command: "echo".to_string(),
            args: vec!["hi".to_string()],
            require_approval: false,
        }]);
        let mut history = vec![Message {
            images: Vec::new(),
            role: Role::User,
            content: "go".to_string(),
        }];
        let config = AgentConfig {
            max_steps: 6,
            max_repeated_calls: 2,
            ..AgentConfig::default()
        };

        let result = run_agent_turn(&provider, "", &mut history, &registry, &config, |_, _| true)
            .await
            .unwrap();

        assert_eq!(
            result.tools_used.len(),
            2,
            "third identical call is not run"
        );
        assert_eq!(result.steps.len(), 3);
        assert_eq!(result.steps[2].status, "repeated");
        let seen = provider.seen_histories.lock().unwrap();
        let feedback = &seen[3].last().unwrap().content;
        assert!(feedback.contains("status=\"blocked\""));
        assert_eq!(result.final_text, "Giving up on the tool.");
    }

    #[tokio::test]
    async fn long_tool_output_is_truncated_for_the_model_but_not_for_the_ui() {
        let provider = MockProvider::new(vec![
            "<tool_call>{\"name\":\"spam\",\"input\":\"\"}</tool_call>",
            "done",
        ]);
        let registry = ToolRegistry::new(vec![ModToolSpec {
            name: "spam".to_string(),
            description: "lots of output".to_string(),
            command: "sh".to_string(),
            args: vec!["-c".to_string(), "seq 1 5000".to_string()],
            require_approval: false,
        }]);
        let mut history = vec![Message {
            images: Vec::new(),
            role: Role::User,
            content: "go".to_string(),
        }];
        let config = AgentConfig {
            max_tool_output_chars: 500,
            ..AgentConfig::default()
        };

        let result = run_agent_turn(&provider, "", &mut history, &registry, &config, |_, _| true)
            .await
            .unwrap();

        assert!(
            result.steps[0].stdout.contains("\n2500\n"),
            "UI keeps the full output"
        );
        let seen = provider.seen_histories.lock().unwrap();
        let fed_back = &seen[1].last().unwrap().content;
        assert!(fed_back.contains("truncated"));
        assert!(fed_back.contains("5000"), "tail kept");
        assert!(!fed_back.contains("\n2500\n"), "middle cut");
    }

    struct StreamingMockProvider {
        step_chunks: Mutex<VecDeque<(Vec<String>, Option<Usage>)>>,
    }

    impl StreamingMockProvider {
        fn new(steps: Vec<(Vec<&str>, Option<Usage>)>) -> Self {
            let queue = steps
                .into_iter()
                .map(|(chunks, usage)| (chunks.into_iter().map(String::from).collect(), usage))
                .collect();
            Self {
                step_chunks: Mutex::new(queue),
            }
        }
    }

    #[async_trait]
    impl LlmProvider for StreamingMockProvider {
        async fn chat(&self, _system_prompt: &str, _messages: &[Message]) -> Result<LlmResponse> {
            unreachable!("run_agent_turn_streaming should call chat_stream")
        }

        async fn chat_stream(
            &self,
            _system_prompt: &str,
            _messages: &[Message],
            on_chunk: &mut (dyn for<'a> FnMut(&'a str) + Send),
        ) -> Result<LlmResponse> {
            let (chunks, usage) = self
                .step_chunks
                .lock()
                .unwrap()
                .pop_front()
                .unwrap_or_else(|| (vec!["fallback".to_string()], None));
            let mut full = String::new();
            for chunk in chunks {
                on_chunk(&chunk);
                full.push_str(&chunk);
            }
            Ok(LlmResponse { text: full, usage })
        }
    }

    #[tokio::test]
    async fn streaming_agent_turn_emits_chunks_and_agent_steps_with_duration_and_status() {
        let provider = StreamingMockProvider::new(vec![
            (
                vec![
                    "<tool_call>",
                    "{\"name\":\"echo_step\",\"input\":\"hi\"}",
                    "</tool_call>",
                ],
                Some(Usage {
                    prompt_tokens: 100,
                    output_tokens: 20,
                    cached_tokens: 50,
                }),
            ),
            (
                vec!["Done: ", "streamed answer."],
                Some(Usage {
                    prompt_tokens: 140,
                    output_tokens: 15,
                    cached_tokens: 100,
                }),
            ),
        ]);

        let registry = ToolRegistry::new(vec![ModToolSpec {
            name: "echo_step".to_string(),
            description: "Echo test output".to_string(),
            command: "echo".to_string(),
            args: vec!["step_output".to_string()],
            require_approval: false,
        }]);

        let mut history = vec![Message {
            images: Vec::new(),
            role: Role::User,
            content: "Run echo_step".to_string(),
        }];

        let mut received_chunks = Vec::new();
        let mut received_steps = Vec::new();

        let result = run_agent_turn_streaming(
            &provider,
            "You are helpful.",
            &mut history,
            &registry,
            &AgentConfig::default(),
            |_, _| true,
            |chunk| received_chunks.push(chunk.to_string()),
            |step| received_steps.push(step.clone()),
        )
        .await
        .expect("streaming agent turn should succeed");

        assert_eq!(result.final_text, "Done: streamed answer.");
        assert_eq!(result.steps_taken, 2);
        assert_eq!(result.tools_used, vec!["echo_step".to_string()]);
        assert_eq!(
            received_chunks,
            vec![
                "<tool_call>",
                "{\"name\":\"echo_step\",\"input\":\"hi\"}",
                "</tool_call>",
                "Done: ",
                "streamed answer.",
            ]
        );

        assert_eq!(received_steps.len(), 1);
        assert_eq!(result.steps.len(), 1);
        let step = &result.steps[0];
        assert_eq!(step.step_index, 1);
        assert_eq!(step.tool_name, "echo_step");
        assert_eq!(step.command, "echo step_output");
        assert_eq!(step.input, "hi");
        assert!(step.stdout.contains("step_output"));
        assert!(step.success);
        assert_eq!(step.status, "ok");
        assert!(step.duration_ms < 10_000);

        let usage = result.usage.expect("usage should be accumulated");
        assert_eq!(usage.prompt_tokens, 240);
        assert_eq!(usage.output_tokens, 35);
        assert_eq!(usage.cached_tokens, 150);
    }
}
