use std::path::{Path, PathBuf};
use std::time::Duration;

use anyhow::{Context, Result, anyhow, bail};
use serde::{Deserialize, Deserializer, Serialize};
use tokio::process::Command;
use tokio::time::timeout;

use crate::dev_tools;
use crate::mods::{LoadedMod, ModToolSpec};

const TOOL_TIMEOUT_SECS: u64 = 15;
const TOOL_CALL_OPEN: &str = "<tool_call>";
const TOOL_CALL_CLOSE: &str = "</tool_call>";

/// คำสั่งเรียกใช้ tool ที่ LLM ส่งออกมาในบล็อก <tool_call>{...}</tool_call>
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ToolCall {
    pub name: String,
    /// Usually a string; a JSON object or number (models often send one) is kept as its
    /// JSON text, which built-in tools parse.
    #[serde(default, deserialize_with = "input_as_string")]
    pub input: String,
}

fn input_as_string<'de, D: Deserializer<'de>>(de: D) -> std::result::Result<String, D::Error> {
    Ok(match serde_json::Value::deserialize(de)? {
        serde_json::Value::String(s) => s,
        serde_json::Value::Null => String::new(),
        other => other.to_string(),
    })
}

/// ผลลัพธ์จากการรัน tool command
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ToolOutput {
    pub stdout: String,
    pub stderr: String,
    pub success: bool,
}

/// คลังรวมเครื่องมือของ Mod ที่เปิดใช้งานอยู่ในเซสชันปัจจุบัน
#[derive(Debug, Clone, Default)]
pub struct ToolRegistry {
    tools: Vec<ModToolSpec>,
    /// Folder the built-in dev tools work in; `None` = no built-ins registered.
    builtin_root: Option<PathBuf>,
}

impl ToolRegistry {
    pub fn new(tools: Vec<ModToolSpec>) -> Self {
        Self {
            tools,
            builtin_root: None,
        }
    }

    pub fn from_mods(mods: &[LoadedMod]) -> Self {
        let mut tools = Vec::new();
        for m in mods {
            tools.extend(m.manifest.tools.iter().cloned());
        }
        Self::new(tools)
    }

    pub fn from_mod(m: &LoadedMod) -> Self {
        Self::new(m.manifest.tools.clone())
    }

    /// Adds the read-only built-in dev tools (read_file_range, search_code, git_status,
    /// git_diff, git_log), working inside `root`. A mod tool with the same name wins.
    pub fn with_builtin_dev_tools(mut self, root: &Path) -> Self {
        for spec in dev_tools::builtin_specs() {
            if self.find(&spec.name).is_none() {
                self.tools.push(spec);
            }
        }
        self.builtin_root = Some(root.to_path_buf());
        self
    }

    pub fn has_builtin_dev_tools(&self) -> bool {
        self.builtin_root.is_some()
    }

    pub fn is_empty(&self) -> bool {
        self.tools.is_empty()
    }

    pub fn list(&self) -> &[ModToolSpec] {
        &self.tools
    }

    pub fn find(&self, name: &str) -> Option<&ModToolSpec> {
        self.tools.iter().find(|t| t.name == name)
    }

    /// สร้างคำแนะนำสำหรับต่อท้าย System Prompt เพื่อให้ LLM เรียกใช้ tool ได้ถูกต้อง
    pub fn render_tool_schema_prompt(&self) -> String {
        if self.tools.is_empty() {
            return String::new();
        }

        let mut out = String::from(
            "# Available Tools\n\
             You can invoke a tool when needed by outputting a single block in this exact format:\n\
             <tool_call>{\"name\":\"tool_name\",\"input\":\"optional input string\"}</tool_call>\n\n\
             After calling a tool, wait for the `<tool_result>` message before giving your final answer.\n\
             Available tools:\n",
        );

        for tool in &self.tools {
            let approval_note = if tool.require_approval {
                "requires user approval"
            } else {
                "auto-approved"
            };
            out.push_str(&format!(
                "- `{}` ({}): {}\n",
                tool.name, approval_note, tool.description
            ));
        }

        out
    }

    /// รัน tool ตามชื่อใน ToolCall พร้อม timeout 15 วินาที
    pub async fn execute(&self, call: &ToolCall) -> Result<ToolOutput> {
        let spec = self
            .find(&call.name)
            .ok_or_else(|| anyhow!("ไม่พบ tool '{}'", call.name))?;

        if spec.command == dev_tools::BUILTIN_COMMAND {
            let root = self
                .builtin_root
                .as_deref()
                .ok_or_else(|| anyhow!("built-in tool '{}' has no workspace", call.name))?;
            return dev_tools::run_builtin(&call.name, &call.input, root).await;
        }

        let mut cmd = Command::new(&spec.command);
        cmd.args(&spec.args);
        if !call.input.is_empty() {
            cmd.env("OMEGAZ_TOOL_INPUT", &call.input);
        }
        cmd.kill_on_drop(true);

        let output = match timeout(Duration::from_secs(TOOL_TIMEOUT_SECS), cmd.output()).await {
            Ok(res) => res.with_context(|| {
                format!(
                    "รันคำสั่ง '{}' สำหรับ tool '{}' ไม่สำเร็จ",
                    spec.command, spec.name
                )
            })?,
            Err(_) => bail!(
                "tool '{}' หมดเวลา (เกิน {} วินาที)",
                spec.name,
                TOOL_TIMEOUT_SECS
            ),
        };

        Ok(ToolOutput {
            stdout: String::from_utf8_lossy(&output.stdout).into_owned(),
            stderr: String::from_utf8_lossy(&output.stderr).into_owned(),
            success: output.status.success(),
        })
    }
}

/// แยกบล็อก `<tool_call>{...}</tool_call>` ออกจากข้อความตอบกลับของ LLM
pub fn parse_tool_call(text: &str) -> Option<ToolCall> {
    let start = text.find(TOOL_CALL_OPEN)?;
    let after_open = &text[start + TOOL_CALL_OPEN.len()..];
    let end = after_open.find(TOOL_CALL_CLOSE)?;
    let json_str = after_open[..end].trim();
    serde_json::from_str::<ToolCall>(json_str).ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_tool(name: &str, require_approval: bool) -> ModToolSpec {
        ModToolSpec {
            name: name.to_string(),
            description: format!("Description for {name}"),
            command: "echo".to_string(),
            args: vec!["ok".to_string()],
            require_approval,
        }
    }

    #[test]
    fn parse_tool_call_extracts_json_with_surrounding_text() {
        let reply = "Let me check git status first.\n<tool_call>{\"name\":\"git_status\",\"input\":\"--branch\"}</tool_call>\nThanks.";
        let call = parse_tool_call(reply).expect("should parse tool call");
        assert_eq!(
            call,
            ToolCall {
                name: "git_status".to_string(),
                input: "--branch".to_string(),
            }
        );
    }

    #[test]
    fn parse_tool_call_defaults_missing_input() {
        let reply = "<tool_call>{\"name\":\"git_status\"}</tool_call>";
        let call = parse_tool_call(reply).expect("should parse without input field");
        assert_eq!(call.name, "git_status");
        assert_eq!(call.input, "");
    }

    #[test]
    fn parse_tool_call_returns_none_for_plain_or_invalid_text() {
        assert!(parse_tool_call("Just a normal assistant reply.").is_none());
        assert!(parse_tool_call("<tool_call>not valid json</tool_call>").is_none());
        assert!(parse_tool_call("<tool_call>{\"name\":\"git_status\"}").is_none());
    }

    #[test]
    fn parse_tool_call_accepts_object_input() {
        let call = parse_tool_call(
            r#"<tool_call>{"name":"read_file_range","input":{"path":"a.rs","start_line":2}}</tool_call>"#,
        )
        .expect("object input parses");
        let v: serde_json::Value = serde_json::from_str(&call.input).unwrap();
        assert_eq!(v["path"], "a.rs");
        assert_eq!(v["start_line"], 2);
    }

    #[tokio::test]
    async fn builtin_tools_run_in_process_and_mod_tools_keep_their_names() {
        let root = std::env::temp_dir().join(format!(
            "omegaz-registry-{}",
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&root).unwrap();
        std::fs::write(root.join("hello.txt"), "hi there\n").unwrap();

        let registry =
            ToolRegistry::new(vec![sample_tool("git_status", true)]).with_builtin_dev_tools(&root);
        // the mod's git_status stays (and still needs approval); the other built-ins are added
        assert!(registry.find("git_status").unwrap().require_approval);
        assert!(!registry.find("read_file_range").unwrap().require_approval);

        let out = registry
            .execute(&ToolCall {
                name: "read_file_range".into(),
                input: r#"{"path":"hello.txt"}"#.into(),
            })
            .await
            .unwrap();
        assert!(out.success);
        assert!(out.stdout.contains("1 | hi there"));
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn render_tool_schema_prompt_empty_and_populated() {
        let empty = ToolRegistry::default();
        assert!(empty.render_tool_schema_prompt().is_empty());

        let registry = ToolRegistry::new(vec![
            sample_tool("git_status", false),
            sample_tool("cargo_test", true),
        ]);
        let prompt = registry.render_tool_schema_prompt();
        assert!(prompt.contains("<tool_call>"));
        assert!(prompt.contains("git_status"));
        assert!(prompt.contains("auto-approved"));
        assert!(prompt.contains("cargo_test"));
        assert!(prompt.contains("requires user approval"));
    }
}
