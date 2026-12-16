pub mod acp;
pub mod agy_cli;
pub mod anthropic;
pub mod claude_code;
pub mod cli_stream;
pub mod detect;
pub mod gemini;
pub mod gemini_cli;
pub mod models;
pub mod ollama;
pub mod openai;
pub mod opencode;
pub mod quota;

use anyhow::{Context, Result, bail};
use async_trait::async_trait;

use crate::config::{ProfileConfig, ProviderSettings};
use agy_cli::AgyCliProvider;
use anthropic::AnthropicProvider;
use claude_code::ClaudeCodeProvider;
pub use cli_stream::{PermissionDecision, PermissionHandler, PermissionRequest, ProviderActivity};
use gemini::GeminiProvider;
use gemini_cli::GeminiCliProvider;
use ollama::OllamaProvider;
use openai::OpenAiProvider;
use opencode::OpenCodeProvider;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Role {
    User,
    Assistant,
}

/// An image attached to a user message, already base64-encoded. Providers that support
/// vision serialize this as their native image part; CLI agents get a file path note in
/// the text content instead (they read the file themselves).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MessageImage {
    pub media_type: String,
    pub data_base64: String,
}

#[derive(Debug, Clone)]
pub struct Message {
    pub role: Role,
    pub content: String,
    pub images: Vec<MessageImage>,
}

impl Message {
    pub fn text(role: Role, content: impl Into<String>) -> Self {
        Self {
            role,
            content: content.into(),
            images: Vec::new(),
        }
    }
}

#[derive(Debug, Clone, Default)]
pub struct Usage {
    pub prompt_tokens: u32,
    pub output_tokens: u32,
    pub cached_tokens: u32,
}

#[derive(Debug, Clone)]
pub struct LlmResponse {
    pub text: String,
    pub usage: Option<Usage>,
}

/// Trait กลางสำหรับทุก LLM Provider (agy-cli, claude-code, opencode, gemini, gemini-cli, ollama, anthropic, openai)
#[async_trait]
pub trait LlmProvider: Send + Sync {
    async fn chat(&self, system_prompt: &str, messages: &[Message]) -> Result<LlmResponse>;

    async fn chat_stream(
        &self,
        system_prompt: &str,
        messages: &[Message],
        on_chunk: &mut (dyn for<'a> FnMut(&'a str) + Send),
    ) -> Result<LlmResponse> {
        let resp = self.chat(system_prompt, messages).await?;
        on_chunk(&resp.text);
        Ok(resp)
    }

    /// Like [`chat_stream`](Self::chat_stream), and also reports what an agentic provider
    /// is doing (reading a file, running a command). Providers without that insight keep
    /// the default, which reports nothing extra.
    async fn chat_stream_observed(
        &self,
        system_prompt: &str,
        messages: &[Message],
        on_chunk: &mut (dyn for<'a> FnMut(&'a str) + Send),
        _on_activity: &mut (dyn for<'a> FnMut(&'a ProviderActivity) + Send),
    ) -> Result<LlmResponse> {
        self.chat_stream(system_prompt, messages, on_chunk).await
    }

    /// Route the agent's tool-permission prompts to `handler` (an Allow / Deny UI).
    /// Returns false when this provider can't ask, in which case tools that need
    /// permission are refused as before.
    fn set_permission_handler(&mut self, _handler: PermissionHandler) -> bool {
        false
    }
}

/// Helper ภายใน crate (pub(crate)) สำหรับรวม system_prompt + messages ส่งให้ CLI providers
pub(crate) fn format_cli_prompt(system_prompt: &str, messages: &[Message]) -> String {
    let mut buf = String::new();

    if !system_prompt.trim().is_empty() {
        buf.push_str("<system>\n");
        buf.push_str(system_prompt.trim());
        buf.push_str("\n</system>\n\n");
    }

    buf.push_str(&format_messages_only(messages));
    buf
}

/// Helper ภายใน crate สำหรับรวมเฉพาะข้อความสนทนา (ใช้กับ CLI ที่มี flag --system-prompt แยก เช่น claude)
pub(crate) fn format_messages_only(messages: &[Message]) -> String {
    if messages.len() == 1 && messages[0].role == Role::User {
        return messages[0].content.trim().to_string();
    }

    let mut buf = String::new();
    for msg in messages {
        let label = match msg.role {
            Role::User => "User",
            Role::Assistant => "Assistant",
        };
        buf.push_str(&format!("{label}: {}\n\n", msg.content.trim()));
    }
    buf
}

fn belongs_to_other_provider(env_var: &str, provider: &str) -> bool {
    let upper = env_var.to_ascii_uppercase();
    match provider {
        "gemini" => upper.contains("ANTHROPIC") || upper.contains("OPENAI"),
        "anthropic" => upper.contains("GEMINI") || upper.contains("OPENAI"),
        "openai" => upper.contains("GEMINI") || upper.contains("ANTHROPIC"),
        _ => false,
    }
}

/// หาชื่อ environment variable สำหรับ API key ตามลำดับความสำคัญ:
/// 1. `settings.api_key_env` (ถ้าตั้งไว้และไม่ว่าง)
/// 2. `profile.api_key_env` (ถ้าไม่ว่างและไม่ได้เป็น key ของ provider อื่น)
/// 3. `models::default_api_key_env(provider)`
fn resolve_api_key_env(
    provider: &str,
    profile_env: &str,
    settings: Option<&ProviderSettings>,
) -> String {
    if let Some(env_name) = settings
        .and_then(|s| s.api_key_env.as_deref())
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        return env_name.to_string();
    }

    let trimmed_profile_env = profile_env.trim();
    if !trimmed_profile_env.is_empty() && !belongs_to_other_provider(trimmed_profile_env, provider)
    {
        return trimmed_profile_env.to_string();
    }

    models::default_api_key_env(provider).to_string()
}

fn read_api_key_for_provider(
    provider: &str,
    profile_env: &str,
    settings: Option<&ProviderSettings>,
) -> Result<String> {
    let key_env = resolve_api_key_env(provider, profile_env, settings);
    std::env::var(&key_env).with_context(|| {
        format!(
            "ไม่พบ environment variable '{key_env}' — ลองรัน `export {key_env}=YOUR_KEY` ก่อนนะครับ"
        )
    })
}

/// Factory สร้าง Provider ตามค่าใน ProfileConfig และ ProviderSettings (คืนเป็น Box<dyn LlmProvider>)
pub fn create_provider_with_settings(
    profile: &ProfileConfig,
    settings: Option<&ProviderSettings>,
) -> Result<Box<dyn LlmProvider>> {
    create_provider_in_dir(profile, settings, None)
}

/// Like [`create_provider_with_settings`]; CLI providers (agy, claude, gemini, opencode)
/// run inside `cwd` (the chat's workspace) so their file tools see the right project.
pub fn create_provider_in_dir(
    profile: &ProfileConfig,
    settings: Option<&ProviderSettings>,
    cwd: Option<&std::path::Path>,
) -> Result<Box<dyn LlmProvider>> {
    let cwd = cwd.map(std::path::Path::to_path_buf);
    let provider = profile.provider.as_str();
    match provider {
        "gemini" => {
            let api_key = read_api_key_for_provider(provider, &profile.api_key_env, settings)?;
            Ok(Box::new(GeminiProvider::new(
                api_key,
                profile.model.clone(),
            )))
        }
        "anthropic" => {
            let api_key = read_api_key_for_provider(provider, &profile.api_key_env, settings)?;
            Ok(Box::new(AnthropicProvider::new(
                api_key,
                profile.model.clone(),
            )))
        }
        "openai" => {
            let api_key = read_api_key_for_provider(provider, &profile.api_key_env, settings)?;
            Ok(Box::new(OpenAiProvider::new(
                api_key,
                profile.model.clone(),
            )))
        }
        "ollama" => {
            let base_url = settings.and_then(|s| s.base_url.clone());
            Ok(Box::new(OllamaProvider::with_host(
                base_url,
                profile.model.clone(),
            )))
        }
        "gemini-cli" => Ok(Box::new(
            GeminiCliProvider::new(profile.model.clone()).in_dir(cwd),
        )),
        "agy-cli" => {
            let effort = settings.and_then(|s| s.effort.clone());
            Ok(Box::new(
                AgyCliProvider::with_effort(profile.model.clone(), effort).in_dir(cwd),
            ))
        }
        "claude-code" => {
            let effort = settings.and_then(|s| s.effort.clone());
            Ok(Box::new(
                ClaudeCodeProvider::with_effort(profile.model.clone(), effort).in_dir(cwd),
            ))
        }
        "opencode" => Ok(Box::new(
            OpenCodeProvider::new(profile.model.clone()).in_dir(cwd),
        )),
        other => bail!(
            "ยังไม่รองรับ provider '{other}' (ตอนนี้รองรับ: ollama, anthropic, openai, agy-cli, claude-code, opencode, gemini-cli, gemini)"
        ),
    }
}

/// CLI agents read files, run commands and load their own context files (CLAUDE.md,
/// AGENTS.md…) inside their own turn. Model APIs don't: omegaZ gives those the built-in
/// dev tools and the workspace's AGENTS.md instead.
pub fn provider_runs_own_tools(provider: &str) -> bool {
    matches!(
        provider,
        "claude-code" | "agy-cli" | "opencode" | "gemini-cli"
    )
}

/// Factory สร้าง Provider ตามค่าใน ProfileConfig (คืนเป็น Box<dyn LlmProvider>)
pub fn create_provider(profile: &ProfileConfig) -> Result<Box<dyn LlmProvider>> {
    create_provider_with_settings(profile, None)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resolve_api_key_env_prevents_cross_provider_key_leak() {
        // Don't pass GEMINI_API_KEY to openai or anthropic
        assert_eq!(
            resolve_api_key_env("openai", "GEMINI_API_KEY", None),
            "OPENAI_API_KEY"
        );
        assert_eq!(
            resolve_api_key_env("anthropic", "COMPANY_GEMINI_API_KEY", None),
            "ANTHROPIC_API_KEY"
        );
        assert_eq!(
            resolve_api_key_env("gemini", "OPENAI_API_KEY", None),
            "GEMINI_API_KEY"
        );

        // Custom non-conflicting profile env var is respected
        assert_eq!(
            resolve_api_key_env("openai", "MY_CUSTOM_KEY", None),
            "MY_CUSTOM_KEY"
        );

        // ProviderSettings.api_key_env has highest priority
        let settings = ProviderSettings {
            api_key_env: Some("WORK_OPENAI_KEY".to_string()),
            ..Default::default()
        };
        assert_eq!(
            resolve_api_key_env("openai", "GEMINI_API_KEY", Some(&settings)),
            "WORK_OPENAI_KEY"
        );

        // Empty profile env falls back to default
        assert_eq!(resolve_api_key_env("gemini", "", None), "GEMINI_API_KEY");
    }
}
