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
        let mut cmd = crate::platform::tokio_command("opencode");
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
        let mut cmd = crate::platform::tokio_command("opencode");
        cmd.arg("acp");
        // OpenCode allows edits / commands by default; make non-read tools ask
        // (merged over the user's own config) so the app's Allow / Deny prompt decides
        cmd.env(
            "OPENCODE_CONFIG_CONTENT",
            r#"{"permission":{"*":"ask","read":"allow","grep":"allow","glob":"allow","list":"allow","edit":"ask","bash":"ask","webfetch":"ask","websearch":"ask","external_directory":"ask","subagent":"ask"}}"#,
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

#[cfg(test)]
mod tests {
    use super::*;
    use std::ffi::OsStr;

    #[test]
    fn acp_command_sets_default_ask_permission_config() {
        let provider = OpenCodeProvider::new("auto".to_string());
        let acp = provider.acp_command();
        let config_val = acp
            .cmd
            .as_std()
            .get_envs()
            .find_map(|(k, v)| {
                if k == OsStr::new("OPENCODE_CONFIG_CONTENT") {
                    v.and_then(|s| s.to_str())
                } else {
                    None
                }
            })
            .expect("OPENCODE_CONFIG_CONTENT env var should be set");

        let parsed: serde_json::Value =
            serde_json::from_str(config_val).expect("OPENCODE_CONFIG_CONTENT should be valid JSON");
        let perms = parsed
            .get("permission")
            .and_then(|v| v.as_object())
            .expect("permission object should exist");

        assert_eq!(perms.get("*").and_then(|v| v.as_str()), Some("ask"));
        for allowed in ["read", "grep", "glob", "list"] {
            assert_eq!(
                perms.get(allowed).and_then(|v| v.as_str()),
                Some("allow"),
                "{allowed} should be allowed"
            );
        }
        for asked in [
            "edit",
            "bash",
            "webfetch",
            "websearch",
            "external_directory",
            "subagent",
        ] {
            assert_eq!(
                perms.get(asked).and_then(|v| v.as_str()),
                Some("ask"),
                "{asked} should ask"
            );
        }
    }
}
