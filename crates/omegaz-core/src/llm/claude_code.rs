use anyhow::Result;
use async_trait::async_trait;
use tokio::process::Command;

use super::cli_stream::{run_cli_interactive, run_cli_streaming};
use super::{
    LlmProvider, LlmResponse, Message, PermissionHandler, ProviderActivity, format_messages_only,
};

/// Provider ที่เรียกใช้ Claude Code CLI (`claude --print ...`)
pub struct ClaudeCodeProvider {
    model: String,
    effort: Option<String>,
    cwd: Option<std::path::PathBuf>,
    /// when set, tool permission prompts are answered by this (the app's Allow / Deny UI)
    permission: Option<PermissionHandler>,
}

impl ClaudeCodeProvider {
    pub fn new(model: String) -> Self {
        Self::with_effort(model, None)
    }

    pub fn with_effort(model: String, effort: Option<String>) -> Self {
        let effort = effort
            .map(|e| e.trim().to_string())
            .filter(|e| !e.is_empty());
        Self {
            model,
            effort,
            cwd: None,
            permission: None,
        }
    }

    /// Run the CLI in this folder (the chat's workspace) instead of the app's own cwd
    pub fn in_dir(mut self, cwd: Option<std::path::PathBuf>) -> Self {
        self.cwd = cwd;
        self
    }

    /// `claude --print` in stream-json mode (needs `--verbose`); partial messages give
    /// real token streaming. With a permission handler the prompt goes in on stdin
    /// and permission prompts come back to us instead of being auto-denied.
    fn command(&self, system_prompt: &str, messages: &[Message]) -> Command {
        let prompt = format_messages_only(messages);
        let mut cmd = crate::platform::tokio_command("claude");
        cmd.arg("--print")
            .arg("--output-format")
            .arg("stream-json")
            .arg("--verbose")
            .arg("--include-partial-messages")
            .arg("--no-session-persistence");
        if !system_prompt.trim().is_empty() {
            cmd.arg("--system-prompt").arg(system_prompt.trim());
        }
        if !self.model.trim().is_empty() && self.model != "auto" {
            cmd.arg("--model").arg(&self.model);
        }
        if let Some(ref effort) = self.effort {
            cmd.arg("--effort").arg(effort);
        }
        if self.permission.is_some() {
            cmd.arg("--input-format")
                .arg("stream-json")
                .arg("--permission-prompt-tool")
                .arg("stdio");
        } else {
            cmd.arg(&prompt);
        }
        if let Some(dir) = &self.cwd {
            cmd.current_dir(dir);
        }
        cmd
    }
}

#[async_trait]
impl LlmProvider for ClaudeCodeProvider {
    async fn chat(&self, system_prompt: &str, messages: &[Message]) -> Result<LlmResponse> {
        run_cli_streaming(
            self.command(system_prompt, messages),
            "claude",
            &mut |_| {},
            &mut |_| {},
        )
        .await
    }

    async fn chat_stream(
        &self,
        system_prompt: &str,
        messages: &[Message],
        on_chunk: &mut (dyn for<'a> FnMut(&'a str) + Send),
    ) -> Result<LlmResponse> {
        run_cli_streaming(
            self.command(system_prompt, messages),
            "claude",
            on_chunk,
            &mut |_| {},
        )
        .await
    }

    async fn chat_stream_observed(
        &self,
        system_prompt: &str,
        messages: &[Message],
        on_chunk: &mut (dyn for<'a> FnMut(&'a str) + Send),
        on_activity: &mut (dyn for<'a> FnMut(&'a ProviderActivity) + Send),
    ) -> Result<LlmResponse> {
        if let Some(handler) = &self.permission {
            return run_cli_interactive(
                self.command(system_prompt, messages),
                "claude",
                &format_messages_only(messages),
                handler.clone(),
                on_chunk,
                on_activity,
            )
            .await;
        }
        run_cli_streaming(
            self.command(system_prompt, messages),
            "claude",
            on_chunk,
            on_activity,
        )
        .await
    }

    fn set_permission_handler(&mut self, handler: PermissionHandler) -> bool {
        self.permission = Some(handler);
        true
    }
}
