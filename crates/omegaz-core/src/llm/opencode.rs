use anyhow::Result;
use async_trait::async_trait;
use tokio::process::Command;

use super::acp::{AcpCommand, run_acp_turn};
use super::cli_stream::run_cli_streaming;
use super::{
    LlmProvider, LlmResponse, Message, PermissionHandler, ProviderActivity, format_cli_prompt,
};

/// Provider ที่เรียกใช้ OpenCode CLI (`opencode run --archived ...`)
pub struct OpenCodeProvider {
    model: String,
    cwd: Option<std::path::PathBuf>,
    /// when set, runs over ACP so permission prompts reach the app's Allow / Deny UI
    permission: Option<PermissionHandler>,
}

impl OpenCodeProvider {
    pub fn new(model: String) -> Self {
        Self {
            model,
            cwd: None,
            permission: None,
        }
    }

    /// Run the CLI in this folder (the chat's workspace) instead of the app's own cwd
    pub fn in_dir(mut self, cwd: Option<std::path::PathBuf>) -> Self {
        self.cwd = cwd;
        self
    }

    /// `opencode run --format json` so tool calls show up live in the UI
    fn command(&self, system_prompt: &str, messages: &[Message]) -> Command {
        let prompt = format_cli_prompt(system_prompt, messages);
        let mut cmd = Command::new("opencode");
        cmd.arg("run").arg("--archived").arg("--format").arg("json");
        if !self.model.trim().is_empty() && self.model != "auto" {
            cmd.arg("--model").arg(&self.model);
        }
        cmd.arg(&prompt);
        if let Some(dir) = &self.cwd {
            cmd.current_dir(dir);
        }
        cmd
    }

    /// The same agent over the Agent Client Protocol (asks permission instead of
    /// auto-denying)
    fn acp_command(&self) -> AcpCommand {
        let mut cmd = Command::new("opencode");
        cmd.arg("acp");
        // OpenCode allows edits / commands by default; make them ask (merged over the
        // user's own config) so the app's Allow / Deny prompt decides
        cmd.env(
            "OPENCODE_CONFIG_CONTENT",
            r#"{"permission":{"edit":"ask","bash":"ask","webfetch":"ask"}}"#,
        );
        AcpCommand {
            label: "opencode",
            cmd,
            model: Some(self.model.clone()),
        }
    }
}

#[async_trait]
impl LlmProvider for OpenCodeProvider {
    async fn chat(&self, system_prompt: &str, messages: &[Message]) -> Result<LlmResponse> {
        run_cli_streaming(
            self.command(system_prompt, messages),
            "opencode",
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
            "opencode",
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
            let cwd = match &self.cwd {
                Some(dir) => dir.clone(),
                None => std::env::current_dir()?,
            };
            return run_acp_turn(
                self.acp_command(),
                &cwd,
                &format_cli_prompt(system_prompt, messages),
                handler.clone(),
                on_chunk,
                on_activity,
            )
            .await;
        }
        run_cli_streaming(
            self.command(system_prompt, messages),
            "opencode",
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
