use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::{Instant, SystemTime, UNIX_EPOCH};

use omegaz_core::agent::{self, AgentConfig, AgentStep};
use omegaz_core::coding;
use omegaz_core::config::{self, Config, PrivacyLevel, ProfileConfig, ProviderSettings};
use omegaz_core::cowork::{
    self, CoworkAutonomy, CoworkStep, CoworkStore, CoworkTask, StepStatus, TaskStatus,
};
use omegaz_core::dev_tools;
use omegaz_core::learning::{self, LearningProposal};
use omegaz_core::llm::{self, LlmProvider, Message, Role, detect::DetectedCliProvider};
use omegaz_core::mods::{self, ModToolSpec};
use omegaz_core::observability::{self, TurnMetrics};
use omegaz_core::patch;
use omegaz_core::privacy;
use omegaz_core::rag::{self, KnowledgeStore, RagHit};
use omegaz_core::research::{self, CitationChunk};
use omegaz_core::sessions::{SessionStore, SessionSummary};
use omegaz_core::sql_guard;
use omegaz_core::themes::{self, ThemeDefinition};
use omegaz_core::tools::{ToolCall, ToolRegistry};
use omegaz_core::usage::{
    DailyProviderUsage, DailyUsageSummary, ProfileUsageTotals, ProviderUsageTotals, UsageStore,
};
use serde::{Deserialize, Serialize};
use tokio::process::Command;

use crate::attachments::{
    self, AttachmentDto, MAX_ATTACHMENT_TEXT_CHARS, MAX_ATTACHMENTS_PER_MESSAGE,
};
use tokio::sync::oneshot;
use tokio::task::JoinSet;

const MAX_DIFF_PREVIEW_CHARS: usize = 12_000;
const MAX_MENTION_CHARS: usize = 10_000;
const RESEARCH_CHUNK_MAX_CHARS: usize = 1_600;
const AUTO_TITLE_MAX_CHARS: usize = 60;
const AUTO_TITLE_EXCERPT_CHARS: usize = 600;

#[derive(Debug, Clone, Serialize)]
pub struct ProfileSummaryDto {
    pub name: String,
    pub provider: String,
    pub model: String,
    pub privacy: String,
    pub allowed_providers: Vec<String>,
    pub api_key_env: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct ApiProviderStatusDto {
    pub id: String,
    pub label: String,
    pub api_key_env: String,
    pub configured: bool,
    pub base_url: Option<String>,
    pub default_model: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct AppInfoDto {
    pub home: String,
    pub initialized: bool,
    pub default_profile: String,
    pub profiles: Vec<ProfileSummaryDto>,
}

#[derive(Debug, Clone, Serialize)]
pub struct ModSummaryDto {
    pub id: String,
    /// "local" | "link"
    pub source: String,
    /// profile ที่อนุญาต (ว่าง = ทุก profile)
    pub profiles: Vec<String>,
    pub name: String,
    pub version: String,
    pub description: String,
    pub category: String,
    pub tags: Vec<String>,
    pub knowledge_count: usize,
    pub cag_preview: String,
    pub ui_panel_title: Option<String>,
    pub ui_panel_html: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ChatMessageDto {
    pub role: String,
    pub content: String,
    #[serde(default)]
    pub attachments: Vec<AttachmentDto>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct AskRequestDto {
    pub profile: String,
    #[serde(default, alias = "modName")]
    pub mod_name: Option<String>,
    #[serde(default, alias = "providerOverride")]
    pub provider_override: Option<String>,
    #[serde(default, alias = "modelOverride")]
    pub model_override: Option<String>,
    #[serde(default, alias = "effortOverride")]
    pub effort_override: Option<String>,
    #[serde(default, alias = "useRag")]
    pub use_rag: bool,
    #[serde(default, alias = "sessionId")]
    pub session_id: Option<String>,
    /// Project folder for this chat: CLI providers run inside it and the model is asked
    /// to propose changes as diffs the user applies with one click.
    #[serde(default)]
    pub workspace: Option<String>,
    pub messages: Vec<ChatMessageDto>,
}

#[derive(Default)]
pub struct StreamCancelRegistry {
    senders: Mutex<HashMap<String, oneshot::Sender<()>>>,
}

impl StreamCancelRegistry {
    fn register(&self, request_id: String) -> oneshot::Receiver<()> {
        let (tx, rx) = oneshot::channel();
        if let Ok(mut map) = self.senders.lock() {
            map.insert(request_id, tx);
        }
        rx
    }

    fn cancel(&self, request_id: &str) -> bool {
        let sender = self
            .senders
            .lock()
            .ok()
            .and_then(|mut map| map.remove(request_id));
        match sender {
            Some(tx) => tx.send(()).is_ok(),
            None => false,
        }
    }

    fn remove(&self, request_id: &str) {
        if let Ok(mut map) = self.senders.lock() {
            map.remove(request_id);
        }
    }
}

struct CancelRegistrationGuard<'a> {
    registry: &'a StreamCancelRegistry,
    request_id: String,
}

impl Drop for CancelRegistrationGuard<'_> {
    fn drop(&mut self) {
        self.registry.remove(&self.request_id);
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct PendingToolCallDto {
    pub mod_name: String,
    pub tool_name: String,
    pub description: String,
    pub command: String,
    pub input: String,
    pub diff_preview: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct ToolOutputDto {
    pub stdout: String,
    pub stderr: String,
    pub success: bool,
}

#[derive(Debug, Clone, Serialize)]
pub struct AskResponseDto {
    pub text: String,
    pub provider: String,
    pub model: String,
    pub tools_used: Vec<String>,
    pub rag_hits: Vec<RagHit>,
    pub pending_tool_call: Option<PendingToolCallDto>,
    pub metrics: TurnMetrics,
    pub steps: Vec<AgentStep>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(tag = "event", content = "data", rename_all = "camelCase")]
pub enum ChatStreamEvent {
    /// What the backend is doing right now, so the UI can show real progress while no
    /// tokens are arriving. `phase`: "preparing" | "waiting" | "toolDone"
    Status {
        phase: String,
        detail: Option<String>,
    },
    /// What an agentic CLI provider is doing inside its turn.
    /// `kind`: "toolStart" (with `tool`, `detail`, `summary`) | "toolEnd" (with `ok`, `error`)
    Activity {
        kind: String,
        tool: Option<String>,
        detail: Option<String>,
        summary: Option<String>,
        ok: Option<bool>,
        error: Option<String>,
    },
    Token {
        text: String,
    },
    Step(AgentStep),
    PendingApproval(PendingToolCallDto),
    /// The CLI agent wants to use a tool; waits for `respond_permission(id, …)`.
    #[serde(rename_all = "camelCase")]
    PermissionRequest {
        id: String,
        provider: String,
        tool: String,
        detail: Option<String>,
        description: Option<String>,
        input: serde_json::Value,
        /// label for "always allow", or None when it can't be generalised safely
        always_label: Option<String>,
        /// what "always allow" would remember, shown under the buttons
        always_scope: Option<String>,
    },
    /// A tool use allowed automatically by a saved "always allow" rule
    PermissionAuto {
        tool: String,
        detail: Option<String>,
    },
    Done(AskResponseDto),
    Cancelled,
    Error {
        message: String,
    },
}

#[derive(Debug, Clone, Deserialize)]
pub struct CompareRequestDto {
    pub profile: String,
    pub prompt: String,
    #[serde(default, alias = "modName")]
    pub mod_name: Option<String>,
    pub providers: Vec<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct CompareResultDto {
    pub provider: String,
    pub model: String,
    pub text: String,
    pub error: Option<String>,
    pub latency_ms: u64,
    pub redactions: usize,
    pub metrics: Option<TurnMetrics>,
}

#[derive(Debug, Clone, Serialize)]
pub struct ExportedSessionDto {
    pub path: String,
    pub markdown: String,
}

#[derive(Debug, Clone, Deserialize)]
pub struct AutoTitleDto {
    pub profile: String,
    #[serde(alias = "sessionId")]
    pub session_id: String,
    #[serde(default, alias = "providerOverride")]
    pub provider_override: Option<String>,
    #[serde(default, alias = "modelOverride")]
    pub model_override: Option<String>,
    #[serde(alias = "userMessage")]
    pub user_message: String,
    #[serde(alias = "assistantMessage")]
    pub assistant_message: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct UsageDashboardDto {
    pub daily: Vec<DailyUsageSummary>,
    pub by_profile: Vec<ProfileUsageTotals>,
    pub today_tokens: u64,
    pub today_cost_usd: f64,
}

#[derive(Debug, Clone, Deserialize)]
pub struct SaveLearningDto {
    pub profile: String,
    pub title: String,
    pub content: String,
    #[serde(default)]
    pub tags: Vec<String>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct SuggestLearningsDto {
    pub profile: String,
    #[serde(default, alias = "providerOverride")]
    pub provider_override: Option<String>,
    #[serde(default, alias = "modelOverride")]
    pub model_override: Option<String>,
    pub messages: Vec<ChatMessageDto>,
}

#[derive(Debug, Clone, Serialize)]
pub struct ResearchPromptDto {
    pub prompt: String,
    pub chunks: Vec<CitationChunk>,
}

#[derive(Debug, Clone, Serialize)]
pub struct RepoSearchMatchDto {
    pub path: String,
    pub line_number: usize,
    pub line: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct FileMentionContextDto {
    pub path: String,
    pub abs_path: String,
    pub content: String,
    pub truncated: bool,
}

#[derive(Debug, Clone, Serialize)]
pub struct SqlCheckDto {
    pub allowed: bool,
    pub message: String,
    pub statement_kinds: Vec<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct GitFileStatusDto {
    pub status: String,
    pub path: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct GitModStatusDto {
    pub repo_root: String,
    pub branch: String,
    pub files: Vec<GitFileStatusDto>,
    pub diff_preview: String,
}

#[derive(Debug, Clone, Deserialize)]
pub struct CreateCoworkTaskDto {
    pub profile: String,
    pub goal: String,
    #[serde(default)]
    pub workspace: String,
    #[serde(default)]
    pub constraints: String,
    #[serde(default)]
    pub provider: Option<String>,
    #[serde(default)]
    pub model: Option<String>,
    #[serde(default)]
    pub effort: Option<String>,
    #[serde(default)]
    pub autonomy: Option<CoworkAutonomy>,
    /// read_only | ask | half (default) | full
    #[serde(default)]
    pub permission_level: Option<omegaz_core::cowork::PermissionLevel>,
    /// false = work directly in the workspace (default: sandbox copy)
    #[serde(default)]
    pub sandbox: Option<bool>,
    #[serde(default)]
    pub attachments: Vec<AttachmentDto>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(tag = "event", content = "data", rename_all = "camelCase")]
pub enum CoworkStepEvent {
    Token {
        text: String,
    },
    /// What the CLI agent is doing in this step (same shape as ChatStreamEvent::Activity)
    Activity {
        kind: String,
        tool: Option<String>,
        detail: Option<String>,
        summary: Option<String>,
        ok: Option<bool>,
        error: Option<String>,
    },
    /// Same as ChatStreamEvent::PermissionRequest
    #[serde(rename_all = "camelCase")]
    PermissionRequest {
        id: String,
        provider: String,
        tool: String,
        detail: Option<String>,
        description: Option<String>,
        input: serde_json::Value,
        always_label: Option<String>,
        always_scope: Option<String>,
    },
    PermissionAuto {
        tool: String,
        detail: Option<String>,
    },
    StepUpdated(CoworkTask),
    Done(CoworkTask),
    Error {
        message: String,
    },
}

impl From<crate::permissions::PermissionEvent> for ChatStreamEvent {
    fn from(ev: crate::permissions::PermissionEvent) -> Self {
        use crate::permissions::PermissionEvent as P;
        match ev {
            P::Request {
                id,
                provider,
                tool,
                detail,
                description,
                input,
                always_label,
                always_scope,
            } => ChatStreamEvent::PermissionRequest {
                id,
                provider,
                tool,
                detail,
                description,
                input,
                always_label,
                always_scope,
            },
            P::Auto { tool, detail } => ChatStreamEvent::PermissionAuto { tool, detail },
        }
    }
}

impl From<crate::permissions::PermissionEvent> for CoworkStepEvent {
    fn from(ev: crate::permissions::PermissionEvent) -> Self {
        use crate::permissions::PermissionEvent as P;
        match ev {
            P::Request {
                id,
                provider,
                tool,
                detail,
                description,
                input,
                always_label,
                always_scope,
            } => CoworkStepEvent::PermissionRequest {
                id,
                provider,
                tool,
                detail,
                description,
                input,
                always_label,
                always_scope,
            },
            P::Auto { tool, detail } => CoworkStepEvent::PermissionAuto { tool, detail },
        }
    }
}

fn privacy_to_string(level: &PrivacyLevel) -> String {
    match level {
        PrivacyLevel::Standard => "standard".to_string(),
        PrivacyLevel::Strict => "strict".to_string(),
    }
}

fn normalize_effort_override(raw: Option<&str>) -> Option<String> {
    raw.map(str::trim)
        .filter(|s| !s.is_empty() && !s.eq_ignore_ascii_case("auto"))
        .map(ToString::to_string)
}

pub(crate) fn resolve_effective_provider_settings(
    cfg: &Config,
    provider: &str,
    effort_override: Option<&str>,
) -> Option<ProviderSettings> {
    let base = cfg.providers.get(provider);
    match normalize_effort_override(effort_override) {
        Some(effort) => {
            let mut settings = base.cloned().unwrap_or_default();
            settings.effort = Some(effort);
            Some(settings)
        }
        None => base.cloned(),
    }
}

pub(crate) fn load_config_or_default(home: &Path) -> Result<Config, String> {
    if home.join("config.toml").exists() {
        config::load_config(home).map_err(|e| e.to_string())
    } else {
        Ok(Config::default_template())
    }
}

pub(crate) fn resolve_profile_from_config(
    cfg: &Config,
    requested: &str,
) -> Result<(String, ProfileConfig), String> {
    let active_name = if requested.trim().is_empty() {
        cfg.default_profile.as_str()
    } else {
        requested.trim()
    };

    let Some(profile) = cfg.get_profile(active_name) else {
        return Err(format!("ไม่พบ profile '{active_name}' ใน config.toml"));
    };

    Ok((active_name.to_string(), profile.clone()))
}

fn resolve_profile(home: &Path, requested: &str) -> Result<(String, ProfileConfig), String> {
    let cfg = load_config_or_default(home)?;
    resolve_profile_from_config(&cfg, requested)
}

fn build_app_info(home: &Path) -> Result<AppInfoDto, String> {
    let config_path = home.join("config.toml");
    let (cfg, initialized) = if config_path.exists() {
        (config::load_config(home).map_err(|e| e.to_string())?, true)
    } else {
        (Config::default_template(), false)
    };

    let profiles = cfg
        .profiles
        .into_iter()
        .map(|(name, p)| {
            let allowed_providers =
                if matches!(p.privacy, PrivacyLevel::Strict) && p.allowed_providers.is_empty() {
                    privacy::DEFAULT_STRICT_PROVIDERS
                        .iter()
                        .map(|s| (*s).to_string())
                        .collect()
                } else {
                    p.allowed_providers
                };

            ProfileSummaryDto {
                name,
                provider: p.provider,
                model: p.model,
                privacy: privacy_to_string(&p.privacy),
                allowed_providers,
                api_key_env: p.api_key_env,
            }
        })
        .collect();

    Ok(AppInfoDto {
        home: home.display().to_string(),
        initialized,
        default_profile: cfg.default_profile,
        profiles,
    })
}

fn build_api_provider_statuses(cfg: &Config) -> Vec<ApiProviderStatusDto> {
    const API_PROVIDERS: [(&str, &str); 3] = [
        ("gemini", "Google Gemini API"),
        ("anthropic", "Anthropic Claude API"),
        ("openai", "OpenAI API"),
    ];

    API_PROVIDERS
        .into_iter()
        .map(|(id, label)| {
            let settings = cfg.providers.get(id);
            let env_var = settings
                .and_then(|s| s.api_key_env.as_deref())
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(ToString::to_string)
                .unwrap_or_else(|| llm::models::default_api_key_env(id).to_string());
            let configured = !env_var.is_empty()
                && std::env::var(&env_var)
                    .map(|v| !v.trim().is_empty())
                    .unwrap_or(false);

            ApiProviderStatusDto {
                id: id.to_string(),
                label: label.to_string(),
                api_key_env: env_var,
                configured,
                base_url: settings.and_then(|s| s.base_url.clone()),
                default_model: settings.and_then(|s| s.default_model.clone()),
            }
        })
        .collect()
}

fn list_api_provider_status_in_home(home: &Path) -> Result<Vec<ApiProviderStatusDto>, String> {
    let cfg = load_config_or_default(home)?;
    Ok(build_api_provider_statuses(&cfg))
}

fn save_config_in_home(home: &Path, cfg: &Config) -> Result<AppInfoDto, String> {
    let mut cfg = cfg.clone();
    // `theme` and `[ui]` are saved the moment they change (set_active_theme /
    // set_ui_settings). The Settings draft may hold older copies, so keep what is on disk.
    if home.join("config.toml").exists()
        && let Ok(on_disk) = config::load_config(home)
    {
        cfg.theme = on_disk.theme;
        cfg.ui = on_disk.ui;
    }
    // a profile added in Settings needs its knowledge folder
    for profile in cfg.profiles.values() {
        let dir = home.join(&profile.knowledge_dir);
        std::fs::create_dir_all(&dir)
            .map_err(|e| format!("failed to create {}: {e}", dir.display()))?;
    }
    config::save_config(home, &cfg).map_err(|e| e.to_string())?;
    build_app_info(home)
}

fn set_ui_settings_in_home(home: &Path, ui: config::UiSettings) -> Result<Config, String> {
    let mut cfg = load_config_or_default(home)?;
    cfg.ui = ui.normalized();
    for id in [&mut cfg.ui.light_theme, &mut cfg.ui.dark_theme] {
        *id = themes::sanitize_theme_id(id);
    }
    config::save_config(home, &cfg).map_err(|e| e.to_string())?;
    Ok(cfg)
}

/// Deletes a built-in theme's file so the shipped version comes back.
fn reset_theme_in_home(home: &Path, id: &str) -> Result<Vec<ThemeDefinition>, String> {
    let sanitized = themes::sanitize_theme_id(id);
    if !themes::builtin_theme_ids().contains(&sanitized) {
        return Err(format!(
            "'{sanitized}' is not a built-in theme, so there is nothing to reset to"
        ));
    }
    delete_theme_in_home(home, &sanitized)
}

fn list_themes_in_home(home: &Path) -> Result<Vec<ThemeDefinition>, String> {
    let themes_dir = home.join("themes");
    if !themes_dir.exists() {
        themes::init_starter_themes(home).map_err(|e| e.to_string())?;
    }
    themes::load_all_themes(&themes_dir).map_err(|e| e.to_string())
}

fn save_theme_in_home(
    home: &Path,
    theme: &ThemeDefinition,
) -> Result<Vec<ThemeDefinition>, String> {
    let themes_dir = home.join("themes");
    themes::save_theme(&themes_dir, theme).map_err(|e| e.to_string())?;
    themes::load_all_themes(&themes_dir).map_err(|e| e.to_string())
}

fn delete_theme_in_home(home: &Path, id: &str) -> Result<Vec<ThemeDefinition>, String> {
    let themes_dir = home.join("themes");
    themes::delete_theme(&themes_dir, id).map_err(|e| e.to_string())?;
    themes::load_all_themes(&themes_dir).map_err(|e| e.to_string())
}

fn set_active_theme_in_home(home: &Path, id: &str) -> Result<Config, String> {
    let mut cfg = load_config_or_default(home)?;
    cfg.theme = themes::sanitize_theme_id(id);
    config::save_config(home, &cfg).map_err(|e| e.to_string())?;
    Ok(cfg)
}

fn load_mod_summaries(home: &Path) -> Result<Vec<ModSummaryDto>, String> {
    // แสดงเฉพาะ mod ที่เปิดอยู่ (ปิด/เปิดด้วย `omegaz mod disable|enable`)
    let discovery = mods::discover_mods(home).map_err(|e| e.to_string())?;
    Ok(discovery
        .mods
        .into_iter()
        .filter(|entry| entry.enabled)
        .map(|entry| {
            let source = entry.source.to_string();
            let profiles = entry.profiles;
            let m = entry.loaded;
            let cag_preview = m.build_cag_prompt();
            let (ui_panel_title, ui_panel_html) = match m.ui_panel {
                Some(panel) => (Some(panel.title), Some(panel.html)),
                None => (None, None),
            };
            ModSummaryDto {
                id: m.manifest.id,
                source,
                profiles,
                name: m.manifest.name,
                version: m.manifest.version,
                description: m.manifest.description,
                category: m.manifest.category,
                tags: m.manifest.tags,
                knowledge_count: m.knowledge.len(),
                cag_preview,
                ui_panel_title,
                ui_panel_html,
            }
        })
        .collect())
}

fn save_learning_in_home(home: &Path, req: SaveLearningDto) -> Result<String, String> {
    let (_active_name, profile) = resolve_profile(home, &req.profile)?;
    let knowledge_dir = home.join(&profile.knowledge_dir);
    let saved_path =
        learning::save_learning_note(&knowledge_dir, &req.title, &req.tags, &req.content)
            .map_err(|e| e.to_string())?;
    Ok(saved_path.display().to_string())
}

async fn rag_search_hybrid_in_home(
    home: &Path,
    profile_name: &str,
    query: &str,
    limit: usize,
) -> Result<Vec<RagHit>, String> {
    let cfg = load_config_or_default(home)?;
    let (active_name, profile) = resolve_profile_from_config(&cfg, profile_name)?;
    let knowledge_dir = home.join(&profile.knowledge_dir);
    let rag_db_path = home.join("profiles").join(&active_name).join("rag.db");
    let ollama_host = cfg.providers.get("ollama").and_then(|s| s.base_url.clone());
    let embed_model = rag::default_embed_model();
    let query_owned = query.to_string();
    let handle = tokio::runtime::Handle::current();

    tokio::task::spawn_blocking(move || {
        handle.block_on(async move {
            let mut store = KnowledgeStore::open(&rag_db_path).map_err(|e| e.to_string())?;
            store
                .index_directory_hybrid(&knowledge_dir, ollama_host.as_deref(), &embed_model)
                .await
                .map_err(|e| e.to_string())?;
            store
                .search_hybrid(&query_owned, limit, ollama_host.as_deref(), &embed_model)
                .await
                .map_err(|e| e.to_string())
        })
    })
    .await
    .map_err(|e| format!("Hybrid RAG task failed: {e}"))?
}

fn check_sql_inner(sql: &str) -> SqlCheckDto {
    match sql_guard::validate_read_only_sql(sql) {
        Ok(report) => SqlCheckDto {
            allowed: true,
            message: format!(
                "PASS: Read-only SQL ({} statement: {})",
                report.statement_count,
                report.statement_kinds.join(", ")
            ),
            statement_kinds: report.statement_kinds,
        },
        Err(err) => SqlCheckDto {
            allowed: false,
            message: format!("{err:#}"),
            statement_kinds: Vec::new(),
        },
    }
}

fn list_sessions_in_home(home: &Path, profile_name: &str) -> Result<Vec<SessionSummary>, String> {
    let (active_name, _profile) = resolve_profile(home, profile_name)?;
    let db_path = home.join("profiles").join(&active_name).join("sessions.db");
    let store = SessionStore::open(&db_path).map_err(|e| e.to_string())?;
    store.list_sessions(&active_name).map_err(|e| e.to_string())
}

fn load_session_messages_in_home(
    home: &Path,
    profile_name: &str,
    session_id: &str,
) -> Result<Vec<ChatMessageDto>, String> {
    let (active_name, _profile) = resolve_profile(home, profile_name)?;
    let db_path = home.join("profiles").join(&active_name).join("sessions.db");
    let store = SessionStore::open(&db_path).map_err(|e| e.to_string())?;
    let msgs = store
        .load_messages_with_attachments(session_id)
        .map_err(|e| e.to_string())?;
    Ok(msgs
        .into_iter()
        .map(|m| ChatMessageDto {
            role: match m.role {
                Role::User => "user".to_string(),
                Role::Assistant => "assistant".to_string(),
            },
            content: m.content,
            attachments: serde_json::from_str::<Vec<AttachmentDto>>(&m.attachments_json)
                .unwrap_or_default(),
        })
        .collect())
}

fn create_session_in_home(home: &Path, profile_name: &str, title: &str) -> Result<String, String> {
    let (active_name, _profile) = resolve_profile(home, profile_name)?;
    let db_path = home.join("profiles").join(&active_name).join("sessions.db");
    let store = SessionStore::open(&db_path).map_err(|e| e.to_string())?;
    let unix_ms = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_err(|e| e.to_string())?
        .as_millis();
    let session_id = format!("sess-{unix_ms}");
    let clean_title = if title.trim().is_empty() {
        "New Chat"
    } else {
        title.trim()
    };
    store
        .create_session(&session_id, &active_name, clean_title)
        .map_err(|e| e.to_string())?;
    Ok(session_id)
}

fn rename_session_in_home(
    home: &Path,
    profile_name: &str,
    session_id: &str,
    title: &str,
) -> Result<(), String> {
    let (active_name, _profile) = resolve_profile(home, profile_name)?;
    let db_path = home.join("profiles").join(&active_name).join("sessions.db");
    let store = SessionStore::open(&db_path).map_err(|e| e.to_string())?;
    store
        .rename_session(session_id, title)
        .map_err(|e| e.to_string())
}

fn delete_session_in_home(
    home: &Path,
    profile_name: &str,
    session_id: &str,
) -> Result<bool, String> {
    let (active_name, _profile) = resolve_profile(home, profile_name)?;
    let db_path = home.join("profiles").join(&active_name).join("sessions.db");
    let store = SessionStore::open(&db_path).map_err(|e| e.to_string())?;
    store.delete_session(session_id).map_err(|e| e.to_string())
}

fn search_sessions_in_home(
    home: &Path,
    profile_name: &str,
    query: &str,
) -> Result<Vec<SessionSummary>, String> {
    let (active_name, _profile) = resolve_profile(home, profile_name)?;
    let db_path = home.join("profiles").join(&active_name).join("sessions.db");
    let store = SessionStore::open(&db_path).map_err(|e| e.to_string())?;
    store
        .search_sessions(&active_name, query)
        .map_err(|e| e.to_string())
}

fn slugify_export_name(title: &str, fallback: &str) -> String {
    fn to_slug(raw: &str) -> String {
        let mut out = String::new();
        let mut last_dash = false;
        for ch in raw.chars() {
            if ch.is_ascii_alphanumeric() {
                out.push(ch.to_ascii_lowercase());
                last_dash = false;
            } else if !out.is_empty() && !last_dash {
                out.push('-');
                last_dash = true;
            }
            if out.len() >= 64 {
                break;
            }
        }
        out.trim_matches('-').to_string()
    }

    let primary = to_slug(title);
    if !primary.is_empty() {
        return primary;
    }
    let secondary = to_slug(fallback);
    if !secondary.is_empty() {
        return secondary;
    }
    "session".to_string()
}

fn export_session_markdown_in_home(
    home: &Path,
    profile_name: &str,
    session_id: &str,
) -> Result<ExportedSessionDto, String> {
    let (active_name, _profile) = resolve_profile(home, profile_name)?;
    let db_path = home.join("profiles").join(&active_name).join("sessions.db");
    let store = SessionStore::open(&db_path).map_err(|e| e.to_string())?;
    let (title, markdown) = store
        .export_session_markdown(session_id)
        .map_err(|e| e.to_string())?;

    let slug = slugify_export_name(&title, session_id);
    let exports_dir = home.join("exports");
    std::fs::create_dir_all(&exports_dir).map_err(|e| e.to_string())?;
    let file_path = exports_dir.join(format!("{slug}.md"));
    std::fs::write(&file_path, &markdown).map_err(|e| e.to_string())?;

    Ok(ExportedSessionDto {
        path: file_path.display().to_string(),
        markdown,
    })
}

fn sanitize_auto_title(raw: &str, fallback: &str) -> String {
    let first_line = raw
        .lines()
        .map(str::trim)
        .find(|line| !line.is_empty())
        .unwrap_or("");
    let stripped = first_line
        .trim_start_matches(['#', '-', '*', '>', ' '])
        .trim_matches(|c: char| matches!(c, '"' | '\'' | '`' | '“' | '”' | '‘' | '’' | ' '))
        .trim_end_matches(['.', ':', '!', '?'])
        .trim();

    let collapsed = stripped.split_whitespace().collect::<Vec<_>>().join(" ");

    let candidate = if collapsed.is_empty() {
        fallback.split_whitespace().collect::<Vec<_>>().join(" ")
    } else {
        collapsed
    };

    let truncated: String = candidate.chars().take(AUTO_TITLE_MAX_CHARS).collect();
    let final_title = truncated.trim().to_string();
    if final_title.is_empty() {
        "New Chat".to_string()
    } else {
        final_title
    }
}

async fn execute_approved_tool_in_home(
    home: &Path,
    mod_name: &str,
    tool_name: &str,
    input: &str,
) -> Result<ToolOutputDto, String> {
    let m = mods::load_active_mod(home, None, mod_name.trim()).map_err(|e| e.to_string())?;
    let registry = ToolRegistry::from_mod(&m);
    if registry.find(tool_name).is_none() {
        return Err(format!(
            "ไม่พบ tool '{}' ใน mod '{}'",
            tool_name, m.manifest.name
        ));
    }
    let call = ToolCall {
        name: tool_name.to_string(),
        input: input.to_string(),
    };
    let output = registry.execute(&call).await.map_err(|e| e.to_string())?;
    Ok(ToolOutputDto {
        stdout: output.stdout,
        stderr: output.stderr,
        success: output.success,
    })
}

async fn run_git_cmd(repo_path: Option<&str>, args: &[&str]) -> Result<String, String> {
    let mut cmd = omegaz_core::platform::tokio_command("git");
    if let Some(dir) = repo_path.map(str::trim).filter(|s| !s.is_empty()) {
        cmd.current_dir(dir);
    }
    cmd.args(args);

    let output = cmd
        .output()
        .await
        .map_err(|e| format!("Failed to execute git {}: {e}", args.join(" ")))?;

    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr).trim().to_string();
        return Err(if stderr.is_empty() {
            format!(
                "git {} exited with status {}",
                args.join(" "),
                output.status
            )
        } else {
            stderr
        });
    }

    Ok(String::from_utf8_lossy(&output.stdout).into_owned())
}

fn parse_git_short_status(raw: &str) -> Vec<GitFileStatusDto> {
    raw.lines()
        .filter(|line| !line.trim().is_empty())
        .filter_map(|line| {
            if line.len() < 3 {
                return None;
            }
            let status = line[..2].trim().to_string();
            let path = line[3..].trim().to_string();
            if path.is_empty() {
                None
            } else {
                Some(GitFileStatusDto { status, path })
            }
        })
        .collect()
}

fn truncate_chars(text: &str, max_chars: usize) -> String {
    let mut chars = text.chars();
    let truncated: String = chars.by_ref().take(max_chars).collect();
    if chars.next().is_some() {
        format!("{truncated}\n... (diff truncated at {max_chars} chars)")
    } else {
        truncated
    }
}

fn build_pending_tool_diff_preview(command: &str, input: &str) -> Option<String> {
    let trimmed_input = input.trim();
    if let Ok(json) = serde_json::from_str::<serde_json::Value>(trimmed_input) {
        if let (Some(path), Some(new_content)) = (
            json.get("path").and_then(|v| v.as_str()).map(str::trim),
            json.get("new_content").and_then(|v| v.as_str()),
        ) {
            if !path.is_empty() {
                let file_path = Path::new(path);
                if file_path.is_file() {
                    if let Ok(old_content) = std::fs::read_to_string(file_path) {
                        let diff = coding::preview_diff(&old_content, new_content, path);
                        if !diff.trim().is_empty() {
                            return Some(truncate_chars(&diff, MAX_DIFF_PREVIEW_CHARS));
                        }
                    }
                }
            }
            return None;
        }
    }

    let is_git = command.trim() == "git" || command.split_whitespace().next() == Some("git");
    if is_git {
        let candidate_path = serde_json::from_str::<serde_json::Value>(trimmed_input)
            .ok()
            .and_then(|v| v.get("path").and_then(|p| p.as_str()).map(str::to_string))
            .or_else(|| {
                if !trimmed_input.is_empty() && !trimmed_input.contains('\n') {
                    Some(trimmed_input.to_string())
                } else {
                    None
                }
            });

        let mut cmd = omegaz_core::platform::std_command("git");
        cmd.arg("diff");
        if let Some(ref path) = candidate_path {
            let p = Path::new(path);
            if p.is_file() {
                cmd.arg("--").arg(p);
            } else {
                return None;
            }
        }

        if let Ok(output) = cmd.output() {
            if output.status.success() {
                let diff = String::from_utf8_lossy(&output.stdout);
                if !diff.trim().is_empty() {
                    return Some(truncate_chars(&diff, MAX_DIFF_PREVIEW_CHARS));
                }
            }
        }
    }

    None
}

fn build_pending_tool_call(
    mod_name: &str,
    spec: &ModToolSpec,
    call: &ToolCall,
) -> PendingToolCallDto {
    let command = if spec.args.is_empty() {
        spec.command.clone()
    } else {
        format!("{} {}", spec.command, spec.args.join(" "))
    };
    let diff_preview = build_pending_tool_diff_preview(&spec.command, &call.input);
    PendingToolCallDto {
        mod_name: mod_name.to_string(),
        tool_name: spec.name.clone(),
        description: spec.description.clone(),
        command,
        input: call.input.clone(),
        diff_preview,
    }
}

pub(crate) fn record_usage_in_home(
    home: &Path,
    profile_name: &str,
    metrics: &TurnMetrics,
) -> Result<(), String> {
    let db_path = home.join("usage.db");
    let store = UsageStore::open(&db_path).map_err(|e| e.to_string())?;
    store
        .record_turn(profile_name, metrics)
        .map_err(|e| e.to_string())
}

fn get_usage_summary_in_home(home: &Path, days: Option<u32>) -> Result<UsageDashboardDto, String> {
    let limit_days = days.unwrap_or(14).max(1) as usize;
    let db_path = home.join("usage.db");
    let store = UsageStore::open(&db_path).map_err(|e| e.to_string())?;
    let daily = store.daily_summary(limit_days).map_err(|e| e.to_string())?;
    let by_profile = store.profile_totals().map_err(|e| e.to_string())?;
    let (today_tokens, today_cost_usd) = store.today_totals().map_err(|e| e.to_string())?;
    Ok(UsageDashboardDto {
        daily,
        by_profile,
        today_tokens,
        today_cost_usd,
    })
}

struct PreparedAskTurn {
    active_name: String,
    profile: ProfileConfig,
    system_prompt: String,
    registry: ToolRegistry,
    messages: Vec<Message>,
    latest_user_message: Option<String>,
    latest_user_attachments_json: String,
    total_redactions: usize,
    rag_hits: Vec<RagHit>,
    provider: Box<dyn LlmProvider>,
    mod_name_for_tool: String,
    session_id: Option<String>,
}

async fn prepare_ask_turn(
    home: &Path,
    req: AskRequestDto,
    permission: Option<llm::PermissionHandler>,
) -> Result<PreparedAskTurn, String> {
    if req.messages.is_empty() {
        return Err("messages must not be empty".to_string());
    }

    let cfg = load_config_or_default(home)?;
    let (active_name, mut profile) = resolve_profile_from_config(&cfg, &req.profile)?;

    if let Some(p) = req
        .provider_override
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        profile.provider = p.to_string();
        profile.model = "auto".to_string();
    }

    if let Some(m) = req
        .model_override
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        profile.model = m.to_string();
    }

    privacy::check_provider_allowed(
        &profile.privacy,
        &profile.provider,
        &profile.allowed_providers,
    )
    .map_err(|e| e.to_string())?;

    let active_mod_name = req
        .mod_name
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(ToString::to_string);

    let (mut system_prompt, mut registry) = if let Some(name) = active_mod_name.as_deref() {
        let m =
            mods::load_active_mod(&home, Some(&active_name), name).map_err(|e| e.to_string())?;
        (
            m.build_cag_prompt(),
            ToolRegistry::new(m.manifest.tools.clone()),
        )
    } else {
        (
            "You are omegaZ (Ωz), a helpful and concise AI assistant.".to_string(),
            ToolRegistry::new(Vec::new()),
        )
    };

    let mut total_redactions: usize = 0;
    let mut messages = Vec::with_capacity(req.messages.len());
    let is_cli_agent = llm::provider_runs_own_tools(&profile.provider);
    let mut latest_user_message: Option<String> = None;
    let mut latest_user_attachments_json = "[]".to_string();
    let mut attachment_text_budget = MAX_ATTACHMENT_TEXT_CHARS;
    for msg in req.messages {
        let role = match msg.role.as_str() {
            "user" => Role::User,
            "assistant" => Role::Assistant,
            other => return Err(format!("Unsupported message role '{other}'")),
        };
        let mut content = if matches!(role, Role::User) {
            let (redacted, count) = privacy::redact_secrets(&msg.content);
            total_redactions += count;
            redacted
        } else {
            msg.content
        };
        let mut images = Vec::new();
        if matches!(role, Role::User) {
            let original_content = content.clone();
            if !msg.attachments.is_empty() {
                if msg.attachments.len() > MAX_ATTACHMENTS_PER_MESSAGE {
                    return Err(format!(
                        "too many attachments (max {MAX_ATTACHMENTS_PER_MESSAGE} per message)"
                    ));
                }
                let mut notes = String::new();
                for att in &msg.attachments {
                    if att.is_image() {
                        let path = attachments::resolve_attachment_path(home, &active_name, att)?;
                        if is_cli_agent {
                            notes.push_str(&format!(
                                "\n[Attached image: {} — {}]",
                                att.name,
                                path.display()
                            ));
                        } else {
                            let data =
                                attachments::read_attachment_base64(home, &active_name, att)?;
                            let media_type = if att.mime.starts_with("image/") {
                                att.mime.clone()
                            } else {
                                "image/png".to_string()
                            };
                            images.push(llm::MessageImage {
                                media_type,
                                data_base64: data,
                            });
                            notes.push_str(&format!("\n[Attached image: {}]", att.name));
                        }
                    } else {
                        let text = attachments::read_attachment_text(
                            home,
                            &active_name,
                            att,
                            attachment_text_budget.min(MAX_ATTACHMENT_TEXT_CHARS),
                        )?;
                        attachment_text_budget =
                            attachment_text_budget.saturating_sub(text.chars().count());
                        if is_cli_agent {
                            let path =
                                attachments::resolve_attachment_path(home, &active_name, att)?;
                            notes.push_str(&format!(
                                "\n\n[Attached file: {} — {}]\n{}\n[/Attached file]",
                                att.name,
                                path.display(),
                                text
                            ));
                        } else {
                            notes.push_str(&format!(
                                "\n\n[Attached file: {}]\n{}\n[/Attached file]",
                                att.name, text
                            ));
                        }
                    }
                }
                if !notes.is_empty() {
                    content.push_str(&notes);
                }
            }
            latest_user_message = Some(original_content);
            latest_user_attachments_json =
                serde_json::to_string(&msg.attachments).unwrap_or_else(|_| "[]".to_string());
        }
        messages.push(Message {
            role,
            content,
            images,
        });
    }

    let rag_hits = if req.use_rag {
        let last_user_query = latest_user_message.as_deref().unwrap_or("");

        if last_user_query.trim().is_empty() {
            Vec::new()
        } else {
            let hits = rag_search_hybrid_in_home(home, &active_name, last_user_query, 3).await?;
            let rag_context = rag::format_rag_context(&hits);
            if !rag_context.is_empty() {
                system_prompt.push_str("\n\n");
                system_prompt.push_str(&rag_context);
            }
            hits
        }
    } else {
        Vec::new()
    };

    let workspace = match req.workspace.as_deref().map(str::trim) {
        Some(raw) if !raw.is_empty() => {
            Some(patch::resolve_workspace(raw).map_err(|e| format!("{e:#}"))?)
        }
        _ => None,
    };

    let effective_settings = resolve_effective_provider_settings(
        &cfg,
        &profile.provider,
        req.effort_override.as_deref(),
    );
    let mut provider =
        llm::create_provider_in_dir(&profile, effective_settings.as_ref(), workspace.as_deref())
            .map_err(|e| e.to_string())?;
    // a provider that can ask permission edits files itself; others propose diffs
    let can_ask = permission.is_some_and(|h| provider.set_permission_handler(h));
    if let Some(dir) = &workspace {
        system_prompt.push_str("\n\n");
        system_prompt.push_str(&if can_ask {
            patch::workspace_prompt_with_permissions(dir)
        } else {
            patch::workspace_prompt(dir)
        });
        registry = with_workspace_context(registry, &mut system_prompt, &profile.provider, dir);
    }

    let session_id = req
        .session_id
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(ToString::to_string);

    Ok(PreparedAskTurn {
        active_name,
        profile,
        system_prompt,
        registry,
        messages,
        latest_user_message,
        latest_user_attachments_json,
        total_redactions,
        rag_hits,
        provider,
        mod_name_for_tool: active_mod_name.unwrap_or_default(),
        session_id,
    })
}

/// Model APIs (no tools of their own) get the read-only built-in dev tools and the
/// workspace's AGENTS.md. CLI agents read files and their context files themselves, so
/// giving them these would only duplicate work and tokens.
fn with_workspace_context(
    registry: ToolRegistry,
    system_prompt: &mut String,
    provider: &str,
    dir: &Path,
) -> ToolRegistry {
    if llm::provider_runs_own_tools(provider) {
        return registry;
    }
    if let Some(agents_md) = dev_tools::load_agents_md(dir, dev_tools::AGENTS_MD_MAX_CHARS) {
        system_prompt.push_str("\n\n");
        system_prompt.push_str(&agents_md);
    }
    registry.with_builtin_dev_tools(dir)
}

/// Reading code takes a few tool calls; with built-in dev tools the turn gets more steps.
fn agent_config_for(registry: &ToolRegistry) -> AgentConfig {
    if registry.has_builtin_dev_tools() {
        AgentConfig {
            max_steps: 10,
            ..AgentConfig::default()
        }
    } else {
        AgentConfig::default()
    }
}

fn finalize_ask_turn(
    home: &Path,
    prepared: PreparedAskTurn,
    turn: agent::AgentTurnResult,
    pending_tool_call: Option<PendingToolCallDto>,
    started: Instant,
) -> Result<AskResponseDto, String> {
    if let Some(sid) = prepared.session_id.as_deref() {
        let db_path = home
            .join("profiles")
            .join(&prepared.active_name)
            .join("sessions.db");
        let store = SessionStore::open(&db_path).map_err(|e| e.to_string())?;
        if let Some(user_text) = prepared.latest_user_message.as_deref() {
            store
                .append_message_with_attachments(
                    sid,
                    Role::User,
                    user_text,
                    &prepared.latest_user_attachments_json,
                )
                .map_err(|e| e.to_string())?;
        }
        store
            .append_message(sid, Role::Assistant, &turn.final_text)
            .map_err(|e| e.to_string())?;
    }

    let metrics = TurnMetrics::new(
        &prepared.profile.provider,
        &prepared.profile.model,
        started.elapsed().as_millis() as u64,
        turn.usage.as_ref(),
        prepared.total_redactions,
    );
    observability::log_turn_metrics(&metrics);
    record_usage_in_home(home, &prepared.active_name, &metrics)?;

    Ok(AskResponseDto {
        text: turn.final_text,
        provider: prepared.profile.provider,
        model: prepared.profile.model,
        tools_used: turn.tools_used,
        rag_hits: prepared.rag_hits,
        pending_tool_call,
        metrics,
        steps: turn.steps,
    })
}

#[tauri::command]
pub fn get_app_info() -> Result<AppInfoDto, String> {
    let home = config::omegaz_home().map_err(|e| e.to_string())?;
    build_app_info(&home)
}

#[tauri::command]
pub fn init_workspace() -> Result<AppInfoDto, String> {
    let home = config::omegaz_home().map_err(|e| e.to_string())?;
    config::init_config(&home).map_err(|e| e.to_string())?;
    mods::init_starter_mods(&home).map_err(|e| e.to_string())?;
    themes::init_starter_themes(&home).map_err(|e| e.to_string())?;
    build_app_info(&home)
}

#[tauri::command]
pub async fn list_providers() -> Vec<DetectedCliProvider> {
    llm::detect::detect_all_cli_providers().await
}

#[tauri::command]
pub fn list_mods() -> Result<Vec<ModSummaryDto>, String> {
    let home = config::omegaz_home().map_err(|e| e.to_string())?;
    load_mod_summaries(&home)
}

#[tauri::command]
pub async fn ask_llm(req: AskRequestDto) -> Result<AskResponseDto, String> {
    let home = config::omegaz_home().map_err(|e| e.to_string())?;
    let mut prepared = prepare_ask_turn(&home, req, None).await?;
    let started = Instant::now();
    let mod_name_for_tool = prepared.mod_name_for_tool.clone();
    let mut pending_tool_call: Option<PendingToolCallDto> = None;

    // Auto-approve only tools with `require_approval == false`; for approval-gated tools,
    // capture the pending request and deny immediate execution so the UI can ask the user.
    let turn = agent::run_agent_turn(
        prepared.provider.as_ref(),
        &prepared.system_prompt,
        &mut prepared.messages,
        &prepared.registry,
        &agent_config_for(&prepared.registry),
        |spec, call| {
            if pending_tool_call.is_none() {
                pending_tool_call = Some(build_pending_tool_call(&mod_name_for_tool, spec, call));
            }
            false
        },
    )
    .await
    .map_err(|e| e.to_string())?;

    finalize_ask_turn(&home, prepared, turn, pending_tool_call, started)
}

#[tauri::command]
pub fn cancel_stream(
    request_id: String,
    cancel_state: tauri::State<'_, StreamCancelRegistry>,
) -> bool {
    cancel_state.cancel(&request_id)
}

#[tauri::command]
pub async fn ask_llm_stream(
    req: AskRequestDto,
    request_id: String,
    on_event: tauri::ipc::Channel<ChatStreamEvent>,
    cancel_state: tauri::State<'_, StreamCancelRegistry>,
    permissions: tauri::State<'_, crate::permissions::PermissionBroker>,
) -> Result<(), String> {
    let mut cancel_rx = cancel_state.register(request_id.clone());
    let _cancel_guard = CancelRegistrationGuard {
        registry: cancel_state.inner(),
        request_id,
    };

    let home = match config::omegaz_home() {
        Ok(h) => h,
        Err(err) => {
            let message = err.to_string();
            let _ = on_event.send(ChatStreamEvent::Error {
                message: message.clone(),
            });
            return Err(message);
        }
    };

    let _ = on_event.send(ChatStreamEvent::Status {
        phase: "preparing".to_string(),
        detail: req
            .use_rag
            .then(|| "Searching your knowledge base".to_string()),
    });

    let emit_channel = on_event.clone();
    let permission = crate::permissions::permission_handler(
        permissions.inner().clone(),
        req.profile.clone(),
        // label for the card: the override, else the profile's provider
        req.provider_override
            .clone()
            .filter(|p| !p.trim().is_empty())
            .or_else(|| {
                load_config_or_default(&home)
                    .ok()
                    .and_then(|cfg| resolve_profile_from_config(&cfg, &req.profile).ok())
                    .map(|(_, p)| p.provider)
            })
            .unwrap_or_default(),
        std::sync::Arc::new(move |ev| {
            let _ = emit_channel.send(ChatStreamEvent::from(ev));
        }),
        crate::permissions::PermissionPolicy::standard(),
    );
    let mut prepared = match prepare_ask_turn(&home, req, Some(permission)).await {
        Ok(p) => p,
        Err(message) => {
            let _ = on_event.send(ChatStreamEvent::Error {
                message: message.clone(),
            });
            return Err(message);
        }
    };

    let _ = on_event.send(ChatStreamEvent::Status {
        phase: "waiting".to_string(),
        detail: Some(prepared.profile.provider.clone()),
    });

    let started = Instant::now();
    let mod_name_for_tool = prepared.mod_name_for_tool.clone();
    let mut pending_tool_call: Option<PendingToolCallDto> = None;

    let on_event_approval = on_event.clone();
    let on_event_chunk = on_event.clone();
    let on_event_step = on_event.clone();
    let on_event_activity = on_event.clone();

    let turn = {
        let agent_config = agent_config_for(&prepared.registry);
        let run_fut = agent::run_agent_turn_observed(
            prepared.provider.as_ref(),
            &prepared.system_prompt,
            &mut prepared.messages,
            &prepared.registry,
            &agent_config,
            |spec, call| {
                if pending_tool_call.is_none() {
                    let pending = build_pending_tool_call(&mod_name_for_tool, spec, call);
                    let _ =
                        on_event_approval.send(ChatStreamEvent::PendingApproval(pending.clone()));
                    pending_tool_call = Some(pending);
                }
                false
            },
            move |chunk| {
                let _ = on_event_chunk.send(ChatStreamEvent::Token {
                    text: chunk.to_string(),
                });
            },
            move |step| {
                let _ = on_event_step.send(ChatStreamEvent::Step(step.clone()));
                // the agent now sends the tool output back to the model and waits again
                let _ = on_event_step.send(ChatStreamEvent::Status {
                    phase: "toolDone".to_string(),
                    detail: Some(step.tool_name.clone()),
                });
            },
            move |activity| {
                let event = match activity {
                    llm::ProviderActivity::ToolStart {
                        tool,
                        detail,
                        summary,
                    } => ChatStreamEvent::Activity {
                        kind: "toolStart".to_string(),
                        tool: Some(tool.clone()),
                        detail: detail.clone(),
                        summary: summary.clone(),
                        ok: None,
                        error: None,
                    },
                    llm::ProviderActivity::ToolEnd { ok, error } => ChatStreamEvent::Activity {
                        kind: "toolEnd".to_string(),
                        tool: None,
                        detail: None,
                        summary: None,
                        ok: Some(*ok),
                        error: error.clone(),
                    },
                };
                let _ = on_event_activity.send(event);
            },
        );

        tokio::select! {
            _ = &mut cancel_rx => {
                let _ = on_event.send(ChatStreamEvent::Cancelled);
                return Ok(());
            }
            res = run_fut => match res {
                Ok(turn) => turn,
                Err(err) => {
                    let message = err.to_string();
                    let _ = on_event.send(ChatStreamEvent::Error {
                        message: message.clone(),
                    });
                    return Err(message);
                }
            }
        }
    };

    let response = match finalize_ask_turn(&home, prepared, turn, pending_tool_call, started) {
        Ok(resp) => resp,
        Err(message) => {
            let _ = on_event.send(ChatStreamEvent::Error {
                message: message.clone(),
            });
            return Err(message);
        }
    };

    let _ = on_event.send(ChatStreamEvent::Done(response));
    Ok(())
}

#[tauri::command]
pub async fn compare_providers(req: CompareRequestDto) -> Result<Vec<CompareResultDto>, String> {
    if req.prompt.trim().is_empty() {
        return Err("Prompt must not be empty".to_string());
    }
    if req.providers.is_empty() {
        return Err("At least one provider must be selected".to_string());
    }

    let home = config::omegaz_home().map_err(|e| e.to_string())?;
    let cfg = load_config_or_default(&home)?;
    let (active_name, base_profile) = resolve_profile_from_config(&cfg, &req.profile)?;

    let active_mod_name = req
        .mod_name
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(ToString::to_string);

    let system_prompt = if let Some(name) = active_mod_name.as_deref() {
        let m =
            mods::load_active_mod(&home, Some(&active_name), name).map_err(|e| e.to_string())?;
        m.build_cag_prompt()
    } else {
        "You are omegaZ (Ωz), a helpful and concise AI assistant.".to_string()
    };

    let (redacted_prompt, redactions) = privacy::redact_secrets(&req.prompt);
    let provider_count = req.providers.len();
    let mut join_set: JoinSet<(usize, CompareResultDto)> = JoinSet::new();

    for (idx, raw_provider) in req.providers.into_iter().enumerate() {
        let provider_id = raw_provider.trim().to_string();
        let cfg_clone = cfg.clone();
        let mut profile = base_profile.clone();
        let system_prompt_clone = system_prompt.clone();
        let prompt_clone = redacted_prompt.clone();

        join_set.spawn(async move {
            let started = Instant::now();
            if provider_id.is_empty() {
                return (
                    idx,
                    CompareResultDto {
                        provider: provider_id,
                        model: String::new(),
                        text: String::new(),
                        error: Some("Provider name must not be empty".to_string()),
                        latency_ms: started.elapsed().as_millis() as u64,
                        redactions,
                        metrics: None,
                    },
                );
            }

            if provider_id != profile.provider {
                profile.provider = provider_id.clone();
                profile.model = cfg_clone
                    .providers
                    .get(&provider_id)
                    .and_then(|s| s.default_model.clone())
                    .map(|m| m.trim().to_string())
                    .filter(|m| !m.is_empty())
                    .unwrap_or_else(|| "auto".to_string());
            }

            if let Err(err) = privacy::check_provider_allowed(
                &profile.privacy,
                &profile.provider,
                &profile.allowed_providers,
            ) {
                return (
                    idx,
                    CompareResultDto {
                        provider: profile.provider,
                        model: profile.model,
                        text: String::new(),
                        error: Some(err.to_string()),
                        latency_ms: started.elapsed().as_millis() as u64,
                        redactions,
                        metrics: None,
                    },
                );
            }

            let provider_settings = cfg_clone.providers.get(&profile.provider);
            let provider = match llm::create_provider_with_settings(&profile, provider_settings) {
                Ok(p) => p,
                Err(err) => {
                    return (
                        idx,
                        CompareResultDto {
                            provider: profile.provider,
                            model: profile.model,
                            text: String::new(),
                            error: Some(err.to_string()),
                            latency_ms: started.elapsed().as_millis() as u64,
                            redactions,
                            metrics: None,
                        },
                    );
                }
            };

            let messages = [Message {
                images: Vec::new(),
                role: Role::User,
                content: prompt_clone,
            }];
            match provider.chat(&system_prompt_clone, &messages).await {
                Ok(reply) => {
                    let latency_ms = started.elapsed().as_millis() as u64;
                    let metrics = TurnMetrics::new(
                        &profile.provider,
                        &profile.model,
                        latency_ms,
                        reply.usage.as_ref(),
                        redactions,
                    );
                    (
                        idx,
                        CompareResultDto {
                            provider: profile.provider,
                            model: profile.model,
                            text: reply.text,
                            error: None,
                            latency_ms,
                            redactions,
                            metrics: Some(metrics),
                        },
                    )
                }
                Err(err) => (
                    idx,
                    CompareResultDto {
                        provider: profile.provider,
                        model: profile.model,
                        text: String::new(),
                        error: Some(err.to_string()),
                        latency_ms: started.elapsed().as_millis() as u64,
                        redactions,
                        metrics: None,
                    },
                ),
            }
        });
    }

    let mut ordered: Vec<Option<CompareResultDto>> = vec![None; provider_count];
    while let Some(joined) = join_set.join_next().await {
        match joined {
            Ok((idx, result)) => {
                if idx < ordered.len() {
                    ordered[idx] = Some(result);
                }
            }
            Err(err) => {
                tracing::warn!("compare_providers task panicked: {err}");
            }
        }
    }

    let mut results = Vec::with_capacity(provider_count);
    for slot in ordered {
        let Some(result) = slot else {
            continue;
        };
        if result.error.is_none() {
            if let Some(ref metrics) = result.metrics {
                observability::log_turn_metrics(metrics);
                if let Err(err) = record_usage_in_home(&home, &active_name, metrics) {
                    tracing::warn!("Failed to record compare usage: {err}");
                }
            }
        }
        results.push(result);
    }

    Ok(results)
}

#[derive(Debug, Clone, Serialize)]
pub struct ProviderUsageDto {
    /// window in days (0 = all time)
    pub days: u32,
    pub profile: Option<String>,
    pub providers: Vec<ProviderUsageTotals>,
    pub daily: Vec<DailyProviderUsage>,
}

fn get_provider_usage_in_home(
    home: &Path,
    days: u32,
    profile: Option<String>,
) -> Result<ProviderUsageDto, String> {
    let profile = profile
        .map(|p| p.trim().to_string())
        .filter(|p| !p.is_empty());
    let store = UsageStore::open(&home.join("usage.db")).map_err(|e| e.to_string())?;
    let providers = store
        .provider_totals(days, profile.as_deref())
        .map_err(|e| e.to_string())?;
    // the chart only makes sense for a bounded window
    let chart_days = if days == 0 { 30 } else { days };
    let daily = store
        .daily_by_provider(chart_days, profile.as_deref())
        .map_err(|e| e.to_string())?;
    Ok(ProviderUsageDto {
        days,
        profile,
        providers,
        daily,
    })
}

/// Remaining plan quota (5-hour / weekly) for each provider, fetched in parallel.
#[tauri::command]
pub async fn get_provider_quotas(providers: Vec<String>) -> Vec<llm::quota::ProviderQuota> {
    let mut set = JoinSet::new();
    for (i, id) in providers.into_iter().enumerate() {
        set.spawn(async move { (i, llm::quota::fetch_quota(id.trim()).await) });
    }
    let mut out = Vec::new();
    while let Some(Ok(item)) = set.join_next().await {
        out.push(item);
    }
    out.sort_by_key(|(i, _)| *i);
    out.into_iter().map(|(_, q)| q).collect()
}

/// Usage split by provider (and model) over the last `days` days; `profile` filters.
#[tauri::command]
pub fn get_provider_usage(
    days: Option<u32>,
    profile: Option<String>,
) -> Result<ProviderUsageDto, String> {
    let home = config::omegaz_home().map_err(|e| e.to_string())?;
    get_provider_usage_in_home(&home, days.unwrap_or(7), profile)
}

#[tauri::command]
pub fn get_usage_summary(days: Option<u32>) -> Result<UsageDashboardDto, String> {
    let home = config::omegaz_home().map_err(|e| e.to_string())?;
    get_usage_summary_in_home(&home, days)
}

#[tauri::command]
pub fn save_learning(req: SaveLearningDto) -> Result<String, String> {
    let home = config::omegaz_home().map_err(|e| e.to_string())?;
    save_learning_in_home(&home, req)
}

#[tauri::command]
pub async fn rag_search(profile: String, query: String) -> Result<Vec<RagHit>, String> {
    let home = config::omegaz_home().map_err(|e| e.to_string())?;
    rag_search_hybrid_in_home(&home, &profile, &query, 8).await
}

fn should_skip_workspace_dir(name: &str) -> bool {
    matches!(
        name,
        ".git" | "target" | "node_modules" | "dist" | ".next" | ".turbo"
    )
}

fn collect_workspace_files(
    root: &Path,
    dir: &Path,
    needle: &str,
    out: &mut Vec<String>,
) -> Result<(), String> {
    let entries = std::fs::read_dir(dir).map_err(|e| e.to_string())?;
    for entry in entries {
        let Ok(entry) = entry else {
            continue;
        };
        let path = entry.path();
        let Ok(file_type) = entry.file_type() else {
            continue;
        };
        if file_type.is_symlink() {
            continue;
        }
        if file_type.is_dir() {
            if let Some(name) = entry.file_name().to_str() {
                if should_skip_workspace_dir(name) {
                    continue;
                }
            }
            let _ = collect_workspace_files(root, &path, needle, out);
        } else if file_type.is_file() {
            let rel = path
                .strip_prefix(root)
                .unwrap_or(&path)
                .to_string_lossy()
                .replace('\\', "/");
            if needle.is_empty() || rel.to_lowercase().contains(needle) {
                out.push(rel);
            }
        }
    }
    Ok(())
}

fn list_workspace_files_in_dir(
    root: &Path,
    query: &str,
    limit: usize,
) -> Result<Vec<String>, String> {
    if limit == 0 {
        return Ok(Vec::new());
    }
    let needle = query.trim().to_lowercase();
    let mut files = Vec::new();
    collect_workspace_files(root, root, &needle, &mut files)?;
    files.sort();
    files.truncate(limit);
    Ok(files)
}

fn resolve_file_mentions_in_dir(
    root: &Path,
    paths: &[String],
) -> Result<Vec<FileMentionContextDto>, String> {
    let mut results = Vec::new();
    for raw in paths {
        let trimmed = raw.trim();
        if trimmed.is_empty() {
            continue;
        }
        let path_obj = Path::new(trimmed);
        let candidate = if path_obj.is_absolute() {
            PathBuf::from(trimmed)
        } else {
            root.join(trimmed)
        };
        if !candidate.is_file() {
            continue;
        }
        let Ok(raw_content) = std::fs::read_to_string(&candidate) else {
            continue;
        };
        let mut chars = raw_content.chars();
        let content: String = chars.by_ref().take(MAX_MENTION_CHARS).collect();
        let truncated = chars.next().is_some();
        let abs_path = candidate
            .canonicalize()
            .unwrap_or(candidate)
            .display()
            .to_string();
        results.push(FileMentionContextDto {
            path: trimmed.to_string(),
            abs_path,
            content,
            truncated,
        });
    }
    Ok(results)
}

#[tauri::command]
pub async fn open_local_file(path: String) -> Result<(), String> {
    let trimmed = path.trim();
    if trimmed.is_empty() {
        return Err("File path must not be empty".to_string());
    }
    if !Path::new(trimmed).exists() {
        return Err(format!("File does not exist: {trimmed}"));
    }

    #[cfg(target_os = "macos")]
    let mut cmd = {
        let mut c = std::process::Command::new("open");
        c.arg(trimmed);
        c
    };

    #[cfg(target_os = "windows")]
    let mut cmd = {
        let mut c = std::process::Command::new("rundll32");
        c.args(["url.dll,FileProtocolHandler", trimmed]);
        omegaz_core::platform::hide_window_std(&mut c);
        c
    };

    #[cfg(all(unix, not(target_os = "macos")))]
    let mut cmd = {
        let mut c = std::process::Command::new("xdg-open");
        c.arg(trimmed);
        c
    };

    cmd.spawn()
        .map_err(|e| format!("Failed to open local file '{trimmed}': {e}"))?;
    Ok(())
}

#[tauri::command]
pub async fn suggest_learnings(req: SuggestLearningsDto) -> Result<Vec<LearningProposal>, String> {
    if req.messages.is_empty() {
        return Ok(Vec::new());
    }

    let home = config::omegaz_home().map_err(|e| e.to_string())?;
    let cfg = load_config_or_default(&home)?;
    let (_active_name, mut profile) = resolve_profile_from_config(&cfg, &req.profile)?;

    if let Some(p) = req
        .provider_override
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        profile.provider = p.to_string();
        profile.model = "auto".to_string();
    }

    if let Some(m) = req
        .model_override
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        profile.model = m.to_string();
    }

    privacy::check_provider_allowed(
        &profile.privacy,
        &profile.provider,
        &profile.allowed_providers,
    )
    .map_err(|e| e.to_string())?;

    let mut msgs = Vec::with_capacity(req.messages.len());
    for msg in req.messages {
        let role = match msg.role.as_str() {
            "user" => Role::User,
            "assistant" => Role::Assistant,
            other => return Err(format!("Unsupported message role '{other}'")),
        };
        let content = if matches!(role, Role::User) {
            privacy::redact_secrets(&msg.content).0
        } else {
            msg.content
        };
        msgs.push(Message {
            images: Vec::new(),
            role,
            content,
        });
    }

    let provider_settings = cfg.providers.get(&profile.provider);
    let provider = llm::create_provider_with_settings(&profile, provider_settings)
        .map_err(|e| e.to_string())?;

    let prompt = learning::build_auto_learn_prompt(&msgs);
    let system = "You are a concise knowledge-base curator. Respond with ONLY valid JSON.";
    let reply = provider
        .chat(
            system,
            &[Message {
                images: Vec::new(),
                role: Role::User,
                content: prompt,
            }],
        )
        .await
        .map_err(|e| e.to_string())?;

    Ok(learning::parse_learning_proposals(&reply.text))
}

#[tauri::command]
pub async fn prepare_research_prompt(
    source: String,
    question: Option<String>,
) -> Result<ResearchPromptDto, String> {
    let trimmed = source.trim();
    if trimmed.is_empty() {
        return Err("Research source must not be empty".to_string());
    }

    let chunks = if trimmed.starts_with("http://") || trimmed.starts_with("https://") {
        research::fetch_url_chunks(trimmed, RESEARCH_CHUNK_MAX_CHARS)
            .await
            .map_err(|e| e.to_string())?
    } else {
        research::chunk_any_local_file(Path::new(trimmed), RESEARCH_CHUNK_MAX_CHARS)
            .map_err(|e| e.to_string())?
    };

    let q = question
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or("Summarize the key points with citations.");
    let prompt = research::build_citation_prompt(q, &chunks);

    Ok(ResearchPromptDto { prompt, chunks })
}

#[tauri::command]
pub fn search_repo_files(
    query: String,
    max_results: Option<usize>,
    workspace: Option<String>,
) -> Result<Vec<RepoSearchMatchDto>, String> {
    let cwd = chat_workspace_dir(workspace.as_deref())?;
    let matches =
        coding::search_repo(&cwd, &query, max_results.unwrap_or(20)).map_err(|e| e.to_string())?;
    Ok(matches
        .into_iter()
        .map(|m| RepoSearchMatchDto {
            path: m.path.to_string_lossy().replace('\\', "/"),
            line_number: m.line_number,
            line: m.line,
        })
        .collect())
}

#[tauri::command]
pub fn list_workspace_files(
    query: String,
    limit: Option<usize>,
    workspace: Option<String>,
) -> Result<Vec<String>, String> {
    // autocomplete: no usable folder simply means no suggestions
    let Ok(cwd) = chat_workspace_dir(workspace.as_deref()) else {
        return Ok(Vec::new());
    };
    list_workspace_files_in_dir(&cwd, &query, limit.unwrap_or(12))
}

#[tauri::command]
pub fn resolve_file_mentions(
    paths: Vec<String>,
    workspace: Option<String>,
) -> Result<Vec<FileMentionContextDto>, String> {
    let cwd = chat_workspace_dir(workspace.as_deref())?;
    resolve_file_mentions_in_dir(&cwd, &paths)
}

/// The folder Chat's file search and @-mentions work in: the chat's workspace when set,
/// else the process's current folder, but never a too-broad one. An app opened from
/// Finder runs in `/`, and searching from there would scan the whole disk.
fn chat_workspace_dir(workspace: Option<&str>) -> Result<PathBuf, String> {
    if let Some(raw) = workspace.map(str::trim).filter(|w| !w.is_empty()) {
        return patch::resolve_workspace(raw).map_err(|e| format!("{e:#}"));
    }
    let cwd = std::env::current_dir().map_err(|e| e.to_string())?;
    if patch::is_too_broad_workspace(&cwd) {
        return Err("Choose a workspace folder for this chat first (the folder button under the message box).".to_string());
    }
    Ok(cwd)
}

#[tauri::command]
pub fn sql_check(sql: String) -> Result<SqlCheckDto, String> {
    Ok(check_sql_inner(&sql))
}

#[tauri::command]
pub async fn git_mod_status(repo_path: Option<String>) -> Result<GitModStatusDto, String> {
    let dir = repo_path.as_deref();
    let repo_root = run_git_cmd(dir, &["rev-parse", "--show-toplevel"])
        .await?
        .trim()
        .to_string();
    let branch = run_git_cmd(dir, &["branch", "--show-current"])
        .await?
        .trim()
        .to_string();
    let short_status = run_git_cmd(dir, &["status", "--short"]).await?;
    let raw_diff = run_git_cmd(dir, &["diff"]).await?;

    Ok(GitModStatusDto {
        repo_root,
        branch,
        files: parse_git_short_status(&short_status),
        diff_preview: truncate_chars(&raw_diff, MAX_DIFF_PREVIEW_CHARS),
    })
}

#[tauri::command]
pub fn list_sessions(profile: String) -> Result<Vec<SessionSummary>, String> {
    let home = config::omegaz_home().map_err(|e| e.to_string())?;
    list_sessions_in_home(&home, &profile)
}

#[tauri::command]
pub fn load_session_messages(
    profile: String,
    session_id: String,
) -> Result<Vec<ChatMessageDto>, String> {
    let home = config::omegaz_home().map_err(|e| e.to_string())?;
    load_session_messages_in_home(&home, &profile, &session_id)
}

#[tauri::command]
pub fn create_session(profile: String, title: String) -> Result<String, String> {
    let home = config::omegaz_home().map_err(|e| e.to_string())?;
    create_session_in_home(&home, &profile, &title)
}

#[tauri::command]
pub fn rename_session(profile: String, session_id: String, title: String) -> Result<(), String> {
    let home = config::omegaz_home().map_err(|e| e.to_string())?;
    rename_session_in_home(&home, &profile, &session_id, &title)
}

#[tauri::command]
pub fn delete_session(profile: String, session_id: String) -> Result<bool, String> {
    let home = config::omegaz_home().map_err(|e| e.to_string())?;
    delete_session_in_home(&home, &profile, &session_id)
}

#[tauri::command]
pub fn search_sessions(profile: String, query: String) -> Result<Vec<SessionSummary>, String> {
    let home = config::omegaz_home().map_err(|e| e.to_string())?;
    search_sessions_in_home(&home, &profile, &query)
}

#[tauri::command]
pub fn export_session_markdown(
    profile: String,
    session_id: String,
) -> Result<ExportedSessionDto, String> {
    let home = config::omegaz_home().map_err(|e| e.to_string())?;
    export_session_markdown_in_home(&home, &profile, &session_id)
}

#[tauri::command]
pub async fn auto_title_session(req: AutoTitleDto) -> Result<String, String> {
    let home = config::omegaz_home().map_err(|e| e.to_string())?;
    let cfg = load_config_or_default(&home)?;
    let (active_name, mut profile) = resolve_profile_from_config(&cfg, &req.profile)?;

    if let Some(p) = req
        .provider_override
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        profile.provider = p.to_string();
        profile.model = "auto".to_string();
    }

    if let Some(m) = req
        .model_override
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        profile.model = m.to_string();
    }

    privacy::check_provider_allowed(
        &profile.privacy,
        &profile.provider,
        &profile.allowed_providers,
    )
    .map_err(|e| e.to_string())?;

    let (redacted_user, _) = privacy::redact_secrets(&req.user_message);
    let user_excerpt: String = redacted_user
        .chars()
        .take(AUTO_TITLE_EXCERPT_CHARS)
        .collect();
    let assistant_excerpt: String = req
        .assistant_message
        .chars()
        .take(AUTO_TITLE_EXCERPT_CHARS)
        .collect();

    let provider_settings = cfg.providers.get(&profile.provider);
    let provider = llm::create_provider_with_settings(&profile, provider_settings)
        .map_err(|e| e.to_string())?;

    let system = "You generate concise chat session titles. Reply with ONLY a 3 to 6 word title in the same language as the user's message. Plain text only, no quotes, no markdown, no trailing punctuation.";
    let prompt = format!(
        "Generate a concise 3-6 word title for this conversation:\n\nUser: {user_excerpt}\n\nAssistant: {assistant_excerpt}"
    );
    let reply = provider
        .chat(
            system,
            &[Message {
                images: Vec::new(),
                role: Role::User,
                content: prompt,
            }],
        )
        .await
        .map_err(|e| e.to_string())?;

    let title = sanitize_auto_title(&reply.text, &user_excerpt);
    rename_session_in_home(&home, &active_name, &req.session_id, &title)?;
    Ok(title)
}

#[tauri::command]
pub async fn execute_approved_tool(
    mod_name: String,
    tool_name: String,
    input: String,
) -> Result<ToolOutputDto, String> {
    let home = config::omegaz_home().map_err(|e| e.to_string())?;
    execute_approved_tool_in_home(&home, &mod_name, &tool_name, &input).await
}

#[tauri::command]
pub async fn list_provider_models(provider: String) -> Vec<String> {
    let cfg = config::omegaz_home()
        .ok()
        .and_then(|home| load_config_or_default(&home).ok())
        .unwrap_or_else(Config::default_template);
    let provider_id = provider.trim();
    let settings = cfg.providers.get(provider_id);
    llm::models::list_models_for_provider(provider_id, settings).await
}

#[tauri::command]
pub fn list_api_provider_status() -> Result<Vec<ApiProviderStatusDto>, String> {
    let home = config::omegaz_home().map_err(|e| e.to_string())?;
    list_api_provider_status_in_home(&home)
}

#[tauri::command]
pub fn get_config() -> Result<Config, String> {
    let home = config::omegaz_home().map_err(|e| e.to_string())?;
    load_config_or_default(&home)
}

#[tauri::command]
pub fn save_config(cfg: Config) -> Result<AppInfoDto, String> {
    let home = config::omegaz_home().map_err(|e| e.to_string())?;
    save_config_in_home(&home, &cfg)
}

#[tauri::command]
pub fn list_themes() -> Result<Vec<ThemeDefinition>, String> {
    let home = config::omegaz_home().map_err(|e| e.to_string())?;
    list_themes_in_home(&home)
}

#[tauri::command]
pub fn save_theme(theme: ThemeDefinition) -> Result<Vec<ThemeDefinition>, String> {
    let home = config::omegaz_home().map_err(|e| e.to_string())?;
    save_theme_in_home(&home, &theme)
}

#[tauri::command]
pub fn delete_theme(id: String) -> Result<Vec<ThemeDefinition>, String> {
    let home = config::omegaz_home().map_err(|e| e.to_string())?;
    delete_theme_in_home(&home, &id)
}

#[tauri::command]
pub fn set_active_theme(id: String) -> Result<Config, String> {
    let home = config::omegaz_home().map_err(|e| e.to_string())?;
    set_active_theme_in_home(&home, &id)
}

#[tauri::command]
pub fn set_ui_settings(ui: config::UiSettings) -> Result<Config, String> {
    let home = config::omegaz_home().map_err(|e| e.to_string())?;
    set_ui_settings_in_home(&home, ui)
}

#[tauri::command]
pub fn builtin_theme_ids() -> Vec<String> {
    themes::builtin_theme_ids()
}

#[tauri::command]
pub fn reset_theme(id: String) -> Result<Vec<ThemeDefinition>, String> {
    let home = config::omegaz_home().map_err(|e| e.to_string())?;
    reset_theme_in_home(&home, &id)
}

// ---------- Cowork Mode (Phase 1) ----------

pub(crate) fn now_unix_secs() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

fn now_unix_ms() -> u128 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis())
        .unwrap_or(0)
}

fn is_cli_agent_provider(provider: &str) -> bool {
    matches!(
        provider,
        "agy-cli" | "claude-code" | "gemini-cli" | "opencode"
    )
}

pub(crate) fn open_cowork_store(home: &Path) -> Result<CoworkStore, String> {
    CoworkStore::open(&home.join("cowork.db")).map_err(|e| e.to_string())
}

fn build_cowork_steps(titles: Vec<String>) -> Vec<CoworkStep> {
    titles
        .into_iter()
        .enumerate()
        .map(|(idx, title)| CoworkStep {
            id: format!("step-{}", idx + 1),
            title,
            status: StepStatus::Pending,
            output: String::new(),
            actions: Vec::new(),
            started_at: None,
            finished_at: None,
            detail: None,
        })
        .collect()
}

fn fallback_cowork_plan() -> Vec<String> {
    vec![
        "Inspect workspace structure and gather relevant context".to_string(),
        "Implement the requested changes within the stated constraints".to_string(),
        "Verify results, run checks, and summarize key outcomes".to_string(),
    ]
}

fn build_cowork_combined_summary(task: &CoworkTask) -> String {
    let mut lines = Vec::new();
    lines.push(format!("### Cowork Summary: {}", task.goal.trim()));
    if !task.workspace.trim().is_empty() {
        lines.push(format!("- **Workspace:** `{}`", task.workspace.trim()));
    }
    lines.push(format!(
        "- **Completed Steps:** {}/{}",
        task.plan
            .iter()
            .filter(|s| matches!(s.status, StepStatus::Done))
            .count(),
        task.plan.len()
    ));
    lines.push(String::new());
    for (idx, step) in task.plan.iter().enumerate() {
        let excerpt = step
            .output
            .lines()
            .map(str::trim)
            .find(|l| !l.is_empty())
            .unwrap_or("Completed");
        let short: String = excerpt.chars().take(180).collect();
        lines.push(format!(
            "{}. **{}** — {}",
            idx + 1,
            step.title.trim(),
            short
        ));
    }
    lines.join("\n")
}

fn list_cowork_tasks_in_home(home: &Path, profile_name: &str) -> Result<Vec<CoworkTask>, String> {
    let (active_name, _profile) = resolve_profile(home, profile_name)?;
    let store = open_cowork_store(home)?;
    store.list_tasks(&active_name).map_err(|e| e.to_string())
}

fn update_cowork_plan_in_home(
    home: &Path,
    task_id: &str,
    steps: Vec<String>,
) -> Result<CoworkTask, String> {
    // step titles go into every step prompt, so they get the same secret redaction as the
    // goal, rules and guidance
    let cleaned: Vec<String> = steps
        .into_iter()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .map(|s| privacy::redact_secrets(&s).0)
        .collect();
    if cleaned.is_empty() {
        return Err("Plan must contain at least one step".to_string());
    }

    let store = open_cowork_store(home)?;
    let mut task = store
        .get_task(task_id)
        .map_err(|e| e.to_string())?
        .ok_or_else(|| format!("Cowork task '{task_id}' not found"))?;

    task.plan = build_cowork_steps(cleaned);
    task.updated_at = now_unix_secs();
    store.upsert_task(&task).map_err(|e| e.to_string())?;
    Ok(task)
}

fn steer_cowork_task_in_home(
    home: &Path,
    task_id: &str,
    message: &str,
) -> Result<CoworkTask, String> {
    let trimmed = message.trim();
    if trimmed.is_empty() {
        return Err("Steering message must not be empty".to_string());
    }
    let (redacted, _) = privacy::redact_secrets(trimmed);

    let store = open_cowork_store(home)?;
    let mut task = store
        .get_task(task_id)
        .map_err(|e| e.to_string())?
        .ok_or_else(|| format!("Cowork task '{task_id}' not found"))?;

    task.steering.push(redacted);
    task.updated_at = now_unix_secs();
    store.upsert_task(&task).map_err(|e| e.to_string())?;
    Ok(task)
}

fn set_cowork_status_in_home(
    home: &Path,
    task_id: &str,
    status: TaskStatus,
) -> Result<CoworkTask, String> {
    let store = open_cowork_store(home)?;
    let mut task = store
        .get_task(task_id)
        .map_err(|e| e.to_string())?
        .ok_or_else(|| format!("Cowork task '{task_id}' not found"))?;

    task.status = status;
    task.updated_at = now_unix_secs();
    store.upsert_task(&task).map_err(|e| e.to_string())?;
    Ok(task)
}

fn delete_cowork_task_in_home(home: &Path, task_id: &str) -> Result<bool, String> {
    let _ = crate::cowork_review::sandbox_for(home, task_id).remove();
    let store = open_cowork_store(home)?;
    store.delete_task(task_id).map_err(|e| e.to_string())
}

#[tauri::command]
pub fn list_cowork_tasks(profile: String) -> Result<Vec<CoworkTask>, String> {
    let home = config::omegaz_home().map_err(|e| e.to_string())?;
    list_cowork_tasks_in_home(&home, &profile)
}

#[tauri::command]
pub async fn create_cowork_task(req: CreateCoworkTaskDto) -> Result<CoworkTask, String> {
    let raw_goal = req.goal.trim();
    if raw_goal.is_empty() {
        return Err("Goal must not be empty".to_string());
    }

    let home = config::omegaz_home().map_err(|e| e.to_string())?;
    let cfg = load_config_or_default(&home)?;
    let (active_name, mut profile) = resolve_profile_from_config(&cfg, &req.profile)?;

    let chosen_provider = req
        .provider
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(ToString::to_string)
        .unwrap_or_else(|| {
            if is_cli_agent_provider(profile.provider.trim()) {
                profile.provider.trim().to_string()
            } else {
                "agy-cli".to_string()
            }
        });

    let chosen_model = req
        .model
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(ToString::to_string)
        .unwrap_or_else(|| {
            if chosen_provider == profile.provider && !profile.model.trim().is_empty() {
                profile.model.clone()
            } else {
                cfg.providers
                    .get(&chosen_provider)
                    .and_then(|s| s.default_model.as_deref())
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(ToString::to_string)
                    .unwrap_or_else(|| "auto".to_string())
            }
        });

    profile.provider = chosen_provider;
    profile.model = chosen_model;

    privacy::check_provider_allowed(
        &profile.privacy,
        &profile.provider,
        &profile.allowed_providers,
    )
    .map_err(|e| e.to_string())?;

    let (redacted_goal, goal_redactions) = privacy::redact_secrets(raw_goal);
    let (redacted_constraints, constraint_redactions) =
        privacy::redact_secrets(req.constraints.trim());
    let total_redactions = goal_redactions + constraint_redactions;

    // No fallback to the process's current folder: an app opened from Finder runs in `/`,
    // and a task there would try to copy the whole disk into its sandbox.
    let workspace = req.workspace.trim().to_string();
    if workspace.is_empty() {
        return Err("Choose the project folder for this task.".to_string());
    }
    if patch::is_too_broad_workspace(Path::new(&workspace)) {
        return Err(patch::too_broad_workspace_message(Path::new(&workspace)));
    }

    let task_attachments = req.attachments.clone();
    for att in &task_attachments {
        attachments::resolve_attachment_path(&home, &active_name, att)?;
    }

    let cwd_path = PathBuf::from(&workspace);
    let cwd_opt = cwd_path.is_dir().then_some(cwd_path.as_path());
    let cleaned_effort = normalize_effort_override(req.effort.as_deref());
    let effective_settings =
        resolve_effective_provider_settings(&cfg, &profile.provider, cleaned_effort.as_deref());
    let provider = llm::create_provider_in_dir(&profile, effective_settings.as_ref(), cwd_opt)
        .map_err(|e| e.to_string())?;

    let mut plan_prompt = cowork::build_plan_prompt_with_attachments(
        &redacted_goal,
        &workspace,
        &redacted_constraints,
        &task_attachments,
    );
    let is_cli_planner = llm::provider_runs_own_tools(&profile.provider);
    let mut planner_images = Vec::new();
    for att in &task_attachments {
        if att.is_image() && !is_cli_planner {
            let data = attachments::read_attachment_base64(&home, &active_name, att)?;
            planner_images.push(llm::MessageImage {
                media_type: if att.mime.starts_with("image/") {
                    att.mime.clone()
                } else {
                    "image/png".to_string()
                },
                data_base64: data,
            });
        } else if att.is_image() {
            plan_prompt.push_str(&format!("\n[Attached image: {} — {}]", att.name, att.path));
        }
    }
    let system = "You are omegaZ (Ωz) Cowork planner. Break the goal into concrete, actionable steps and return ONLY a JSON array of step titles.";
    let started = Instant::now();
    let reply = provider
        .chat(
            system,
            &[Message {
                role: Role::User,
                content: plan_prompt,
                images: planner_images,
            }],
        )
        .await
        .map_err(|e| e.to_string())?;

    let metrics = TurnMetrics::new(
        &profile.provider,
        &profile.model,
        started.elapsed().as_millis() as u64,
        reply.usage.as_ref(),
        total_redactions,
    );
    observability::log_turn_metrics(&metrics);
    if let Err(err) = record_usage_in_home(&home, &active_name, &metrics) {
        tracing::warn!("Failed to record cowork plan usage: {err}");
    }

    let parsed_steps = cowork::parse_plan_steps(&reply.text);
    let step_titles = if parsed_steps.is_empty() {
        fallback_cowork_plan()
    } else {
        parsed_steps
    };

    let now = now_unix_secs();
    let task = CoworkTask {
        id: format!("cowork-{}", now_unix_ms()),
        profile: active_name,
        goal: redacted_goal,
        workspace,
        constraints: redacted_constraints,
        attachments: task_attachments,
        provider: profile.provider,
        model: profile.model,
        autonomy: req.autonomy.unwrap_or(CoworkAutonomy::Sandbox),
        permission_level: req.permission_level.unwrap_or_default(),
        status: TaskStatus::AwaitingPlanApproval,
        plan: build_cowork_steps(step_titles),
        steering: Vec::new(),
        summary: None,
        effort: cleaned_effort,
        sandbox_disabled: req.sandbox == Some(false),
        sandbox: None,
        review_log: Vec::new(),
        verification: None,
        user_edited: Vec::new(),
        created_at: now,
        updated_at: now,
    };

    let store = open_cowork_store(&home)?;
    store.upsert_task(&task).map_err(|e| e.to_string())?;
    Ok(task)
}

#[tauri::command]
pub fn update_cowork_plan(task_id: String, steps: Vec<String>) -> Result<CoworkTask, String> {
    let home = config::omegaz_home().map_err(|e| e.to_string())?;
    update_cowork_plan_in_home(&home, &task_id, steps)
}

#[tauri::command]
pub fn steer_cowork_task(task_id: String, message: String) -> Result<CoworkTask, String> {
    let home = config::omegaz_home().map_err(|e| e.to_string())?;
    steer_cowork_task_in_home(&home, &task_id, &message)
}

pub type CoworkEmit = std::sync::Arc<dyn Fn(CoworkStepEvent) + Send + Sync>;

/// Run one step of a Cowork task (in its sandbox when it has one). Used by the
/// background runner (`cowork_runner`) and the `run_cowork_step` command.
pub(crate) async fn execute_cowork_step(
    task_id: String,
    step_index: usize,
    emit: CoworkEmit,
    broker: crate::permissions::PermissionBroker,
) -> Result<CoworkTask, String> {
    let emit_err = |msg: String| -> Result<CoworkTask, String> {
        let _ = emit(CoworkStepEvent::Error {
            message: msg.clone(),
        });
        Err(msg)
    };

    let home = match config::omegaz_home() {
        Ok(h) => h,
        Err(e) => return emit_err(e.to_string()),
    };

    let store = match open_cowork_store(&home) {
        Ok(s) => s,
        Err(e) => return emit_err(e),
    };

    let mut task = match store.get_task(&task_id) {
        Ok(Some(t)) => t,
        Ok(None) => return emit_err(format!("Cowork task '{task_id}' not found")),
        Err(e) => return emit_err(e.to_string()),
    };

    if step_index >= task.plan.len() {
        return emit_err(format!(
            "Step index {step_index} out of range (plan has {} steps)",
            task.plan.len()
        ));
    }

    let cfg = match load_config_or_default(&home) {
        Ok(c) => c,
        Err(e) => return emit_err(e),
    };
    let (active_name, mut profile) = match resolve_profile_from_config(&cfg, &task.profile) {
        Ok(res) => res,
        Err(e) => return emit_err(e),
    };
    profile.provider = task.provider.clone();
    profile.model = task.model.clone();

    if let Err(e) = privacy::check_provider_allowed(
        &profile.privacy,
        &profile.provider,
        &profile.allowed_providers,
    ) {
        return emit_err(e.to_string());
    }

    // Sandbox: the agent works on a private copy; changes are reviewed file by file later
    let real_workspace = PathBuf::from(&task.workspace);
    // tasks created before this check may point at `/` (the folder of an app opened from Finder)
    if patch::is_too_broad_workspace(&real_workspace) {
        return emit_err(patch::too_broad_workspace_message(&real_workspace));
    }
    let sandbox_dir = if task.sandbox_disabled || !real_workspace.is_dir() {
        None
    } else {
        let sandbox = crate::cowork_review::sandbox_for(&home, &task.id);
        if task.sandbox.is_none() || !sandbox.exists() {
            let ws = real_workspace.clone();
            let created = tauri::async_runtime::spawn_blocking(move || sandbox.create(&ws)).await;
            match created {
                Ok(Ok(info)) => {
                    task.sandbox = Some(info);
                    if let Err(e) = store.upsert_task(&task) {
                        return emit_err(e.to_string());
                    }
                }
                Ok(Err(e)) => return emit_err(format!("สร้าง sandbox ไม่ได้: {e:#}")),
                Err(e) => return emit_err(e.to_string()),
            }
        }
        task.sandbox.as_ref().map(|s| PathBuf::from(&s.work_dir))
    };
    // Bring task attachments into the sandbox once and keep them out of the changeset.
    if let Some(work) = &sandbox_dir
        && !task.attachments.is_empty()
    {
        let needs_copy = task.attachments.iter().any(|att| {
            let path = Path::new(&att.path);
            !path.starts_with(work) || !path.is_file()
        });
        if needs_copy {
            let sandbox = crate::cowork_review::sandbox_for(&home, &task.id);
            if let Err(e) = sandbox.add_exclude(".omegaz/attachments/") {
                return emit_err(format!("เพิ่ม exclude ของ attachment ใน sandbox ไม่ได้: {e:#}"));
            }
            let dest_dir = work.join(".omegaz").join("attachments");
            let copied = match attachments::copy_attachments_into_dir(
                &home,
                &active_name,
                &task.attachments,
                &dest_dir,
            ) {
                Ok(paths) => paths,
                Err(e) => return emit_err(e),
            };
            for (att, path) in task.attachments.iter_mut().zip(copied) {
                att.path = path.display().to_string();
            }
            if let Err(e) = store.upsert_task(&task) {
                return emit_err(e.to_string());
            }
        }
    }
    let cwd_path = sandbox_dir
        .clone()
        .unwrap_or_else(|| real_workspace.clone());
    let cwd_opt = cwd_path.is_dir().then_some(cwd_path.as_path());
    let cleaned_effort = normalize_effort_override(task.effort.as_deref());
    let effective_settings =
        resolve_effective_provider_settings(&cfg, &profile.provider, cleaned_effort.as_deref());
    let mut provider =
        match llm::create_provider_in_dir(&profile, effective_settings.as_ref(), cwd_opt) {
            Ok(p) => p,
            Err(e) => return emit_err(e.to_string()),
        };
    // Claude Code: file writes / commands show an Allow / Deny card in the Cowork view
    let emit_channel = emit.clone();
    let can_ask = provider.set_permission_handler(crate::permissions::permission_handler(
        broker.clone(),
        active_name.clone(),
        profile.provider.clone(),
        std::sync::Arc::new(move |ev| {
            let _ = emit_channel(CoworkStepEvent::from(ev));
        }),
        // the task's permission level; edits inside the sandbox are reviewed before they
        // reach the workspace, and Full needs a sandbox
        crate::permissions::PermissionPolicy::cowork(task.permission_level, sandbox_dir.clone()),
    ));

    let started_secs = now_unix_secs();
    task.status = TaskStatus::Running;
    task.plan[step_index].status = StepStatus::Running;
    task.plan[step_index].started_at = Some(started_secs);
    task.plan[step_index].finished_at = None;
    task.updated_at = started_secs;

    if let Err(e) = store.upsert_task(&task) {
        return emit_err(e.to_string());
    }
    let _ = emit(CoworkStepEvent::StepUpdated(task.clone()));

    let mut step_prompt = match &sandbox_dir {
        Some(dir) => {
            let mut view = task.clone();
            view.workspace = dir.display().to_string();
            cowork::build_step_prompt(&view, step_index)
        }
        None => cowork::build_step_prompt(&task, step_index),
    };
    let is_cli_agent = llm::provider_runs_own_tools(&profile.provider);
    let mut step_images = Vec::new();
    if !is_cli_agent {
        for att in &task.attachments {
            if att.is_image() {
                let data = match attachments::read_attachment_base64(&home, &active_name, att) {
                    Ok(data) => data,
                    Err(e) => return emit_err(e),
                };
                step_images.push(llm::MessageImage {
                    media_type: if att.mime.starts_with("image/") {
                        att.mime.clone()
                    } else {
                        "image/png".to_string()
                    },
                    data_base64: data,
                });
            } else if sandbox_dir.is_none() {
                let text = match attachments::read_attachment_text(
                    &home,
                    &active_name,
                    att,
                    MAX_ATTACHMENT_TEXT_CHARS,
                ) {
                    Ok(text) => text,
                    Err(e) => return emit_err(e),
                };
                step_prompt.push_str(&format!(
                    "\n\n[Attached file: {}]\n{}\n[/Attached file]",
                    att.name, text
                ));
            }
        }
    }
    let mut system = String::from(
        "You are omegaZ (Ωz) Cowork agent executing a step of an approved plan. Stay strictly within the workspace and constraints, follow all steering instructions, and report clear, concise results in Markdown.",
    );
    if let Some(dir) = &sandbox_dir {
        let perm_note = match task.permission_level {
            omegaz_core::cowork::PermissionLevel::ReadOnly => {
                "Read-only mode: do not edit files or run shell commands."
            }
            omegaz_core::cowork::PermissionLevel::Ask => {
                "Every file edit and shell command asks the user for approval."
            }
            omegaz_core::cowork::PermissionLevel::Half => {
                "File edits in the sandbox are allowed without asking; shell commands still ask the user."
            }
            omegaz_core::cowork::PermissionLevel::Full => {
                "File edits and routine commands in the sandbox run without asking; destructive commands still ask the user."
            }
        };
        system.push_str(&format!(
            "\n\n# Sandbox\nYou are working in `{}`, a private copy of the user's project `{}`. \
             Make every change inside the sandbox copy and never touch the original folder. \
             {} \
             When the plan is done, the user reviews your changes file by file and applies \
             the ones they want. Some ignored folders (node_modules, target, build output) \
             were not copied, so install or build first if a command needs them.",
            dir.display(),
            real_workspace.display(),
            perm_note
        ));
    } else if can_ask && let Some(dir) = cwd_opt {
        system.push_str("\n\n");
        system.push_str(&patch::workspace_prompt_with_permissions(dir));
    }
    // model APIs read the sandbox (or workspace) through the built-in dev tools
    let dev_registry = cwd_opt.map(|dir| {
        with_workspace_context(ToolRegistry::default(), &mut system, &profile.provider, dir)
    });
    let dev_registry = dev_registry.filter(ToolRegistry::has_builtin_dev_tools);
    let started = Instant::now();
    let on_event_chunk = emit.clone();
    let mut on_chunk = move |chunk: &str| {
        let _ = on_event_chunk(CoworkStepEvent::Token {
            text: chunk.to_string(),
        });
    };

    let on_event_activity = emit.clone();
    let mut on_activity = move |activity: &llm::ProviderActivity| {
        let event = match activity {
            llm::ProviderActivity::ToolStart {
                tool,
                detail,
                summary,
            } => CoworkStepEvent::Activity {
                kind: "toolStart".to_string(),
                tool: Some(tool.clone()),
                detail: detail.clone(),
                summary: summary.clone(),
                ok: None,
                error: None,
            },
            llm::ProviderActivity::ToolEnd { ok, error } => CoworkStepEvent::Activity {
                kind: "toolEnd".to_string(),
                tool: None,
                detail: None,
                summary: None,
                ok: Some(*ok),
                error: error.clone(),
            },
        };
        let _ = on_event_activity(event);
    };

    let step_result = match &dev_registry {
        Some(registry) => {
            let on_event_step = emit.clone();
            let mut history = vec![Message {
                role: Role::User,
                content: step_prompt,
                images: step_images,
            }];
            agent::run_agent_turn_observed(
                provider.as_ref(),
                &system,
                &mut history,
                registry,
                &agent_config_for(registry),
                // built-in dev tools are read-only and auto-approved; nothing else is registered
                |_, _| false,
                &mut on_chunk,
                |step: &AgentStep| {
                    on_event_step(CoworkStepEvent::Activity {
                        kind: "toolStart".to_string(),
                        tool: Some(step.tool_name.clone()),
                        detail: Some(step.input.clone()).filter(|s| !s.is_empty()),
                        summary: None,
                        ok: None,
                        error: None,
                    });
                    on_event_step(CoworkStepEvent::Activity {
                        kind: "toolEnd".to_string(),
                        tool: None,
                        detail: None,
                        summary: None,
                        ok: Some(step.success),
                        error: (!step.success).then(|| step.stderr.clone()),
                    });
                },
                &mut on_activity,
            )
            .await
            .map(|turn| llm::LlmResponse {
                text: turn.final_text,
                usage: turn.usage,
            })
        }
        None => {
            provider
                .chat_stream_observed(
                    &system,
                    &[Message {
                        role: Role::User,
                        content: step_prompt,
                        images: step_images,
                    }],
                    &mut on_chunk,
                    &mut on_activity,
                )
                .await
        }
    };
    let reply = match step_result {
        Ok(r) => r,
        Err(e) => {
            let msg = e.to_string();
            let failed_at = now_unix_secs();
            task.plan[step_index].status = StepStatus::Failed;
            task.plan[step_index].finished_at = Some(failed_at);
            task.status = TaskStatus::Failed;
            task.updated_at = failed_at;
            let _ = store.upsert_task(&task);
            let _ = emit(CoworkStepEvent::StepUpdated(task.clone()));
            return emit_err(msg);
        }
    };

    let finished_secs = now_unix_secs();
    // Preserve any steering messages or pause status updated concurrently while the step ran.
    if let Ok(Some(latest)) = store.get_task(&task_id) {
        task.steering = latest.steering;
        if latest.status == TaskStatus::Paused {
            task.status = TaskStatus::Paused;
        }
    }

    task.plan[step_index].status = StepStatus::Done;
    task.plan[step_index].output = reply.text;
    task.plan[step_index].finished_at = Some(finished_secs);

    let metrics = TurnMetrics::new(
        &profile.provider,
        &profile.model,
        started.elapsed().as_millis() as u64,
        reply.usage.as_ref(),
        0,
    );
    observability::log_turn_metrics(&metrics);
    if let Err(err) = record_usage_in_home(&home, &active_name, &metrics) {
        tracing::warn!("Failed to record cowork step usage: {err}");
    }

    let all_done = task
        .plan
        .iter()
        .all(|s| matches!(s.status, StepStatus::Done | StepStatus::Skipped));
    let task_level = task.permission_level;
    let fix_step_added = all_done
        && task.status != TaskStatus::Paused
        && run_verification_gate(
            &home,
            &mut task,
            sandbox_dir.as_deref(),
            &real_workspace,
            crate::permissions::permission_handler(
                broker.clone(),
                active_name.clone(),
                VERIFY_PROVIDER.to_string(),
                {
                    let emit_channel = emit.clone();
                    std::sync::Arc::new(move |ev| {
                        emit_channel(CoworkStepEvent::from(ev));
                    })
                },
                // same level as the agent's own commands
                crate::permissions::PermissionPolicy::cowork(task_level, sandbox_dir.clone()),
            ),
            &emit,
        )
        .await;

    if fix_step_added {
        // the runner picks the new fix step up like any pending step
        if task.autonomy == CoworkAutonomy::AskEveryStep {
            if let Some(fix) = task.plan.last_mut() {
                fix.status = StepStatus::NeedsApproval;
            }
            task.status = TaskStatus::NeedsApproval;
        } else {
            task.status = TaskStatus::Running;
        }
    } else if all_done {
        task.status = TaskStatus::Review;
        task.summary = Some(build_cowork_combined_summary(&task));
    } else if task.autonomy == CoworkAutonomy::AskEveryStep {
        if let Some(next_step) = task
            .plan
            .iter_mut()
            .find(|s| s.status == StepStatus::Pending)
        {
            next_step.status = StepStatus::NeedsApproval;
        }
        task.status = TaskStatus::NeedsApproval;
    } else if task.status != TaskStatus::Paused {
        task.status = TaskStatus::Running;
    }

    task.updated_at = finished_secs;
    if let Err(e) = store.upsert_task(&task) {
        return emit_err(e.to_string());
    }

    let _ = emit(CoworkStepEvent::Done(task.clone()));
    Ok(task)
}

/// Who asks for verification commands (the permission card's label).
const VERIFY_PROVIDER: &str = "omegaz";

/// The Cowork verification gate, run when the last step is done. Returns `true` when it
/// appended a fix step (checks failed and fix attempts are left); otherwise the task goes
/// to review, with `task.verification` saying passed / failed / skipped.
///
/// - Only with a sandbox that has changes: there is nothing to verify otherwise.
/// - The checks come from the *real* workspace's `.omegaz/verify.toml` (or are detected),
///   never the sandbox copy, so the agent can't weaken them by editing that file.
/// - Each command asks first, through the same Allow / Deny prompt (and saved "Always
///   allow" rules) as the agent's own commands: it runs code the agent just wrote.
async fn run_verification_gate(
    home: &Path,
    task: &mut CoworkTask,
    sandbox_dir: Option<&Path>,
    real_workspace: &Path,
    ask: llm::PermissionHandler,
    emit: &CoworkEmit,
) -> bool {
    use omegaz_core::cowork::verify::{self, VerificationState, VerificationStatus};

    let Some(dir) = sandbox_dir else {
        return false;
    };
    let Some((cfg, source)) = verify::load_verify_config(real_workspace) else {
        return false;
    };
    let sandbox = crate::cowork_review::sandbox_for(home, &task.id);
    let has_changes = tauri::async_runtime::spawn_blocking(move || sandbox.changes())
        .await
        .ok()
        .and_then(Result::ok)
        .is_some_and(|changes| !changes.is_empty());
    if !has_changes {
        return false;
    }

    let previous_runs = match &task.verification {
        Some(v) if v.status == VerificationStatus::Fixing => v.runs,
        _ => 0,
    };
    let mut state = VerificationState {
        status: VerificationStatus::Running,
        source,
        runs: previous_runs + 1,
        max_fix_attempts: cfg.max_fix_attempts,
        results: Vec::new(),
        note: None,
    };
    // a fresh store per save: a SQLite connection can't be held across `.await`
    let save = |task: &mut CoworkTask, state: &VerificationState| {
        task.verification = Some(state.clone());
        task.updated_at = now_unix_secs();
        if let Ok(store) = open_cowork_store(home) {
            let _ = store.upsert_task(task);
        }
        emit(CoworkStepEvent::StepUpdated(task.clone()));
    };
    save(task, &state);

    for (i, command) in cfg.commands.iter().enumerate() {
        let decision = ask(omegaz_core::llm::PermissionRequest {
            id: format!("verify-{}-{}-{i}", task.id, state.runs),
            tool: "Bash".to_string(),
            input: serde_json::json!({ "command": command }),
            detail: Some(command.clone()),
            description: Some("Verify the changes in the sandbox".to_string()),
        })
        .await;
        if let llm::PermissionDecision::Deny(_) = decision {
            state.status = VerificationStatus::Skipped;
            state.note = Some(format!(
                "You declined `{command}`, so the changes were not verified."
            ));
            save(task, &state);
            return false;
        }
        let result = verify::run_verify_command(command, dir, cfg.timeout_secs).await;
        let failed = !result.success;
        state.results.push(result);
        save(task, &state);
        if failed {
            break; // later checks usually fail for the same reason
        }
    }

    if state.results.iter().all(|r| r.success) {
        state.status = VerificationStatus::Passed;
        save(task, &state);
        return false;
    }

    let fix_attempts_used = state.runs - 1;
    if fix_attempts_used >= cfg.max_fix_attempts {
        state.status = VerificationStatus::Failed;
        state.note = Some(if cfg.max_fix_attempts == 0 {
            "The checks failed. Review the changes with that in mind.".to_string()
        } else {
            format!(
                "The checks still fail after {} fix attempt(s). Review the changes with that in mind.",
                cfg.max_fix_attempts
            )
        });
        save(task, &state);
        return false;
    }

    let attempt = fix_attempts_used + 1;
    task.plan.push(CoworkStep {
        id: format!("step-{}", task.plan.len() + 1),
        title: format!(
            "Fix the verification failures (attempt {attempt} of {})",
            cfg.max_fix_attempts
        ),
        status: StepStatus::Pending,
        output: String::new(),
        actions: Vec::new(),
        started_at: None,
        finished_at: None,
        detail: Some(verify::failure_summary(&state.results)),
    });
    state.status = VerificationStatus::Fixing;
    save(task, &state);
    true
}

#[tauri::command]
pub async fn run_cowork_step(
    task_id: String,
    step_index: usize,
    on_event: tauri::ipc::Channel<CoworkStepEvent>,
    permissions: tauri::State<'_, crate::permissions::PermissionBroker>,
) -> Result<CoworkTask, String> {
    let emit: CoworkEmit = std::sync::Arc::new(move |ev| {
        let _ = on_event.send(ev);
    });
    execute_cowork_step(task_id, step_index, emit, permissions.inner().clone()).await
}

#[tauri::command]
pub fn set_cowork_status(task_id: String, status: TaskStatus) -> Result<CoworkTask, String> {
    let home = config::omegaz_home().map_err(|e| e.to_string())?;
    set_cowork_status_in_home(&home, &task_id, status)
}

#[tauri::command]
pub fn delete_cowork_task(task_id: String) -> Result<bool, String> {
    let home = config::omegaz_home().map_err(|e| e.to_string())?;
    delete_cowork_task_in_home(&home, &task_id)
}

fn resolve_workspace_root(cwd: &Path) -> &Path {
    cwd.ancestors()
        .find(|ancestor| ancestor.join(".git").exists())
        .unwrap_or(cwd)
}

#[tauri::command]
/// A sensible default project folder: the git root around the current folder, when the
/// app was started from inside a project (`tauri dev`, a terminal). Empty otherwise: an
/// app opened from Finder runs in `/`, and the home folder is no project either, so the
/// person picks the folder instead of getting a dangerous default.
pub fn get_current_workspace() -> Result<String, String> {
    let Ok(cwd) = std::env::current_dir() else {
        return Ok(String::new());
    };
    let root = resolve_workspace_root(&cwd);
    if patch::is_too_broad_workspace(&root) {
        return Ok(String::new());
    }
    Ok(root.to_string_lossy().into_owned())
}

#[tauri::command]
pub async fn pick_workspace_folder() -> Result<Option<String>, String> {
    #[cfg(target_os = "macos")]
    {
        let output = Command::new("osascript")
            .args([
                "-e",
                "POSIX path of (choose folder with prompt \"Select Workspace Folder for omegaZ Cowork\")",
            ])
            .output()
            .await
            .map_err(|e| format!("Failed to open folder picker: {e}"))?;
        if !output.status.success() {
            return Ok(None);
        }
        let path = String::from_utf8_lossy(&output.stdout)
            .trim_end_matches(&['\r', '\n'][..])
            .to_string();
        if path.is_empty() {
            return Ok(None);
        }
        Ok(Some(path))
    }

    #[cfg(target_os = "linux")]
    {
        let output = Command::new("zenity")
            .args([
                "--file-selection",
                "--directory",
                "--title=Select Workspace Folder for omegaZ Cowork",
            ])
            .output()
            .await
            .map_err(|e| format!("Failed to open folder picker: {e}"))?;
        if !output.status.success() {
            return Ok(None);
        }
        let path = String::from_utf8_lossy(&output.stdout).trim().to_string();
        if path.is_empty() {
            return Ok(None);
        }
        Ok(Some(path))
    }

    #[cfg(target_os = "windows")]
    {
        let script = "[Console]::OutputEncoding = [System.Text.Encoding]::UTF8; \
            Add-Type -AssemblyName System.Windows.Forms; \
            $d = New-Object System.Windows.Forms.FolderBrowserDialog; \
            $d.Description = 'Select Workspace Folder for omegaZ Cowork'; \
            if ($d.ShowDialog() -eq [System.Windows.Forms.DialogResult]::OK) { \
                Write-Output $d.SelectedPath \
            }";
        let mut std_cmd = std::process::Command::new("powershell");
        std_cmd.args(["-NoProfile", "-NonInteractive", "-STA", "-Command", script]);
        omegaz_core::platform::hide_window_std(&mut std_cmd);
        let output = Command::from(std_cmd)
            .output()
            .await
            .map_err(|e| format!("Failed to open folder picker: {e}"))?;
        if !output.status.success() {
            return Ok(None);
        }
        let path = String::from_utf8_lossy(&output.stdout).trim().to_string();
        if path.is_empty() {
            return Ok(None);
        }
        Ok(Some(path))
    }

    #[cfg(not(any(target_os = "macos", target_os = "linux", target_os = "windows")))]
    {
        Err("Folder picker is not supported on this platform".to_string())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{SystemTime, UNIX_EPOCH};

    fn unique_temp_dir(label: &str) -> std::path::PathBuf {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .expect("system time")
            .as_nanos();
        std::env::temp_dir().join(format!("omegaz_desktop_test_{label}_{nanos}"))
    }

    #[test]
    fn workspace_context_goes_to_model_apis_only() {
        let dir = unique_temp_dir("ws_context");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("AGENTS.md"), "Always run cargo test.").unwrap();

        let mut prompt = String::from("base");
        let registry =
            with_workspace_context(ToolRegistry::default(), &mut prompt, "claude-code", &dir);
        assert!(
            !registry.has_builtin_dev_tools(),
            "CLI agents bring their own tools"
        );
        assert_eq!(prompt, "base", "and read AGENTS.md themselves");

        let registry = with_workspace_context(ToolRegistry::default(), &mut prompt, "ollama", &dir);
        assert!(registry.has_builtin_dev_tools());
        assert!(registry.find("read_file_range").is_some());
        assert!(prompt.contains("Always run cargo test."));
        assert_eq!(agent_config_for(&registry).max_steps, 10);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn save_config_keeps_theme_and_ui_from_disk_and_creates_knowledge_dirs() {
        let home = unique_temp_dir("save_keeps_ui");
        let mut on_disk = Config::default_template();
        on_disk.theme = "paper-light".into();
        on_disk.ui.ui_scale = 125;
        config::save_config(&home, &on_disk).unwrap();

        // a stale Settings draft, plus a profile added in the UI
        let mut draft = Config::default_template();
        let mut added = draft.profiles["personal"].clone();
        added.knowledge_dir = "profiles/side/knowledge".into();
        draft.profiles.insert("side".into(), added);
        save_config_in_home(&home, &draft).unwrap();

        let saved = config::load_config(&home).unwrap();
        assert_eq!(saved.theme, "paper-light");
        assert_eq!(saved.ui.ui_scale, 125);
        assert!(saved.profiles.contains_key("side"));
        assert!(home.join("profiles/side/knowledge").is_dir());
        let _ = std::fs::remove_dir_all(&home);
    }

    #[test]
    fn reset_theme_only_accepts_builtins_and_restores_them() {
        let home = unique_temp_dir("reset_theme");
        let themes_dir = home.join("themes");
        let mut edited = themes::builtin_themes()
            .into_iter()
            .find(|t| t.id == "obsidian-dark")
            .unwrap();
        edited.tokens.accent = "#ff0000".into();
        themes::save_theme(&themes_dir, &edited).unwrap();

        let restored = reset_theme_in_home(&home, "obsidian-dark").unwrap();
        let obsidian = restored.iter().find(|t| t.id == "obsidian-dark").unwrap();
        assert_ne!(obsidian.tokens.accent, "#ff0000");
        assert!(reset_theme_in_home(&home, "my-custom").is_err());
        let _ = std::fs::remove_dir_all(&home);
    }

    #[test]
    fn set_ui_settings_normalizes_scale_and_theme_ids() {
        let home = unique_temp_dir("set_ui");
        config::save_config(&home, &Config::default_template()).unwrap();
        let ui = config::UiSettings {
            ui_scale: 113,
            light_theme: "Paper Light".into(),
            ..config::UiSettings::default()
        };
        let cfg = set_ui_settings_in_home(&home, ui).unwrap();
        assert_eq!(cfg.ui.ui_scale, 110);
        assert_eq!(cfg.ui.light_theme, "paper-light");
        let _ = std::fs::remove_dir_all(&home);
    }

    #[test]
    fn app_info_returns_default_template_when_uninitialized() {
        let dir = unique_temp_dir("uninit");
        let info = build_app_info(&dir).expect("should succeed when uninitialized");
        assert!(!info.initialized);
        assert_eq!(info.default_profile, "personal");
        assert_eq!(info.profiles.len(), 3);
        assert!(
            info.profiles
                .iter()
                .any(|p| p.name == "company" && p.privacy == "strict")
        );
    }

    #[test]
    fn init_and_list_mods_roundtrip() {
        let dir = unique_temp_dir("init");
        config::init_config(&dir).expect("init_config");
        mods::init_starter_mods(&dir).expect("init_starter_mods");

        let info = build_app_info(&dir).expect("build_app_info");
        assert!(info.initialized);
        assert_eq!(info.profiles.len(), 3);

        let mod_list = load_mod_summaries(&dir).expect("load_mod_summaries");
        assert!(mod_list.len() >= 2);
        let tutor = mod_list
            .iter()
            .find(|m| m.name == "tutor")
            .expect("tutor mod");
        assert_eq!(tutor.knowledge_count, 1);
        assert!(tutor.cag_preview.contains("Knowledge Base"));
        assert_eq!(tutor.ui_panel_title.as_deref(), Some("Feynman Study Deck"));
        assert!(
            tutor
                .ui_panel_html
                .as_deref()
                .unwrap_or("")
                .contains("<html")
        );

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn ask_request_dto_deserializes_snake_case_contract() {
        let raw = r#"{
            "profile": "personal",
            "mod_name": "coder",
            "provider_override": "agy-cli",
            "use_rag": true,
            "session_id": "sess-123",
            "messages": [
                { "role": "user", "content": "hello" }
            ]
        }"#;
        let parsed: AskRequestDto = serde_json::from_str(raw).expect("valid AskRequestDto");
        assert_eq!(parsed.profile, "personal");
        assert_eq!(parsed.mod_name.as_deref(), Some("coder"));
        assert_eq!(parsed.provider_override.as_deref(), Some("agy-cli"));
        assert!(parsed.use_rag);
        assert_eq!(parsed.session_id.as_deref(), Some("sess-123"));
        assert_eq!(parsed.messages.len(), 1);
    }

    #[test]
    fn sql_check_allows_select_and_blocks_drop() {
        let ok = check_sql_inner("SELECT id, name FROM users LIMIT 10");
        assert!(ok.allowed);
        assert_eq!(ok.statement_kinds, vec!["Query".to_string()]);

        let blocked = check_sql_inner("DROP TABLE users");
        assert!(!blocked.allowed);
        assert!(blocked.statement_kinds.is_empty());
    }

    #[tokio::test]
    async fn save_learning_and_rag_search_roundtrip() {
        let dir = unique_temp_dir("rag");
        config::init_config(&dir).expect("init_config");

        let saved = save_learning_in_home(
            &dir,
            SaveLearningDto {
                profile: "personal".to_string(),
                title: "SQLite FTS5".to_string(),
                content: "FTS5 enables fast full text search in SQLite.".to_string(),
                tags: vec!["sqlite".to_string(), "rag".to_string()],
            },
        )
        .expect("save_learning");
        assert!(saved.ends_with("sqlite-fts5.md"));

        let hits = rag_search_hybrid_in_home(&dir, "personal", "FTS5", 8)
            .await
            .expect("rag_search");
        assert_eq!(hits.len(), 1);
        assert!(hits[0].path.ends_with("sqlite-fts5.md"));
        assert!(hits[0].snippet.contains("FTS5"));

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn sessions_list_and_load_roundtrip() {
        let dir = unique_temp_dir("sessions");
        config::init_config(&dir).expect("init_config");

        let db_path = dir.join("profiles").join("personal").join("sessions.db");
        let store = SessionStore::open(&db_path).expect("open session store");
        store
            .create_session("sess-1", "personal", "First Chat")
            .expect("create session");
        store
            .append_message("sess-1", Role::User, "Hi omegaZ")
            .expect("append user");
        store
            .append_message("sess-1", Role::Assistant, "Hello!")
            .expect("append assistant");

        let summaries = list_sessions_in_home(&dir, "personal").expect("list_sessions");
        assert_eq!(summaries.len(), 1);
        assert_eq!(summaries[0].id, "sess-1");
        assert_eq!(summaries[0].message_count, 2);

        let msgs =
            load_session_messages_in_home(&dir, "personal", "sess-1").expect("load_messages");
        assert_eq!(msgs.len(), 2);
        assert_eq!(msgs[0].role, "user");
        assert_eq!(msgs[1].role, "assistant");

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn prepare_ask_turn_attaches_file_text_and_image_parts() {
        use base64::Engine as _;
        let home = unique_temp_dir("ask_attach");
        let mut cfg = Config::default_template();
        let personal = cfg.profiles.get_mut("personal").unwrap();
        personal.provider = "ollama".into();
        personal.model = "llama3.2".into();
        config::save_config(&home, &cfg).unwrap();
        let file = attachments::save_attachment_in_home(
            &home,
            "personal",
            "notes.txt",
            "text/plain",
            &base64::engine::general_purpose::STANDARD.encode(b"HELLO_FROM_FILE"),
        )
        .unwrap();
        let image = attachments::save_attachment_in_home(
            &home,
            "personal",
            "shot.png",
            "image/png",
            &base64::engine::general_purpose::STANDARD.encode([137u8, 80, 78, 71]),
        )
        .unwrap();
        let req = AskRequestDto {
            profile: "personal".into(),
            mod_name: None,
            provider_override: None,
            model_override: None,
            effort_override: None,
            use_rag: false,
            session_id: None,
            workspace: None,
            messages: vec![ChatMessageDto {
                role: "user".into(),
                content: "check".into(),
                attachments: vec![file, image],
            }],
        };
        let prepared = prepare_ask_turn(&home, req, None).await.unwrap();
        assert!(prepared.messages[0].content.contains("HELLO_FROM_FILE"));
        assert_eq!(prepared.messages[0].images.len(), 1);
        assert_eq!(prepared.messages[0].images[0].media_type, "image/png");
        assert!(prepared.latest_user_attachments_json.contains("notes.txt"));
        let _ = std::fs::remove_dir_all(&home);
    }

    #[test]
    fn session_attachments_roundtrip_through_commands() {
        let dir = unique_temp_dir("session_attachments");
        config::init_config(&dir).expect("init_config");
        let db_path = dir.join("profiles").join("personal").join("sessions.db");
        let store = SessionStore::open(&db_path).expect("open");
        store
            .create_session("sess-att", "personal", "Attached")
            .unwrap();
        let json = r#"[{"id":"id1","name":"notes.md","path":"/tmp/notes.md","mime":"text/markdown","kind":"file","size":12}]"#;
        store
            .append_message_with_attachments("sess-att", Role::User, "Look", json)
            .unwrap();
        let loaded = load_session_messages_in_home(&dir, "personal", "sess-att").unwrap();
        assert_eq!(loaded[0].attachments.len(), 1);
        assert_eq!(loaded[0].attachments[0].name, "notes.md");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn parse_git_short_status_and_truncate_diff() {
        let raw = " M Cargo.toml\n?? new_file.rs\nA  added.rs\n";
        let files = parse_git_short_status(raw);
        assert_eq!(files.len(), 3);
        assert_eq!(files[0].status, "M");
        assert_eq!(files[0].path, "Cargo.toml");
        assert_eq!(files[1].status, "??");
        assert_eq!(files[1].path, "new_file.rs");
        assert_eq!(files[2].status, "A");
        assert_eq!(files[2].path, "added.rs");

        let truncated = truncate_chars("abcdefghij", 5);
        assert!(truncated.starts_with("abcde"));
        assert!(truncated.contains("truncated"));
    }

    #[test]
    fn create_session_generates_unique_id_and_lists_it() {
        let dir = unique_temp_dir("create_session");
        config::init_config(&dir).expect("init_config");

        let sid =
            create_session_in_home(&dir, "personal", "Study Session").expect("create_session");
        assert!(sid.starts_with("sess-"));

        let summaries = list_sessions_in_home(&dir, "personal").expect("list_sessions");
        assert_eq!(summaries.len(), 1);
        assert_eq!(summaries[0].id, sid);
        assert_eq!(summaries[0].title, "Study Session");

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn execute_approved_tool_runs_mod_tool() {
        let dir = unique_temp_dir("exec_tool");
        let mod_dir = dir.join("mods").join("demo");
        std::fs::create_dir_all(&mod_dir).expect("create mod dir");
        std::fs::write(mod_dir.join("system.md"), "You are a demo mod.").expect("write system.md");
        std::fs::write(
            mod_dir.join("mod.toml"),
            r#"
name = "demo"
version = "0.1.0"
description = "Demo mod"
category = "test"
tags = []

[[tools]]
name = "say_ok"
description = "Echo ok"
command = "echo"
args = ["approved_ok"]
require_approval = true
"#,
        )
        .expect("write mod.toml");

        let out = execute_approved_tool_in_home(&dir, "demo", "say_ok", "")
            .await
            .expect("execute_approved_tool");
        assert!(out.success);
        assert!(out.stdout.contains("approved_ok"));

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn save_config_roundtrip_and_effective_strict_allowlist() {
        let dir = unique_temp_dir("save_config");
        let mut cfg = Config::default_template();
        cfg.default_profile = "company".to_string();
        if let Some(personal) = cfg.profiles.get_mut("personal") {
            personal.provider = "ollama".to_string();
            personal.model = "gemma4:12b".to_string();
        }
        cfg.providers.insert(
            "ollama".to_string(),
            config::ProviderSettings {
                base_url: Some("http://localhost:11434".to_string()),
                default_model: Some("gemma4:12b".to_string()),
                ..Default::default()
            },
        );

        let info = save_config_in_home(&dir, &cfg).expect("save_config_in_home");
        assert!(info.initialized);
        assert_eq!(info.default_profile, "company");

        let personal = info
            .profiles
            .iter()
            .find(|p| p.name == "personal")
            .expect("personal profile");
        assert_eq!(personal.provider, "ollama");
        assert_eq!(personal.model, "gemma4:12b");
        assert!(personal.allowed_providers.is_empty());

        let company = info
            .profiles
            .iter()
            .find(|p| p.name == "company")
            .expect("company profile");
        assert_eq!(company.privacy, "strict");
        let expected_strict: Vec<String> = privacy::DEFAULT_STRICT_PROVIDERS
            .iter()
            .map(|s| (*s).to_string())
            .collect();
        assert_eq!(company.allowed_providers, expected_strict);

        let reloaded = load_config_or_default(&dir).expect("reload config");
        assert_eq!(reloaded.default_profile, "company");
        assert_eq!(
            reloaded
                .providers
                .get("ollama")
                .and_then(|s| s.base_url.as_deref()),
            Some("http://localhost:11434")
        );

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn list_api_provider_status_checks_env_and_provider_settings() {
        let dir = unique_temp_dir("api_status");
        let mut cfg = Config::default_template();
        cfg.providers.insert(
            "gemini".to_string(),
            config::ProviderSettings {
                api_key_env: Some("OMEGAZ_TEST_DEFINITELY_UNSET_KEY_999".to_string()),
                default_model: Some("gemini-2.5-pro".to_string()),
                ..Default::default()
            },
        );
        cfg.providers.insert(
            "openai".to_string(),
            config::ProviderSettings {
                api_key_env: Some("PATH".to_string()),
                base_url: Some("https://api.example.test/v1".to_string()),
                default_model: Some("gpt-4.1".to_string()),
                ..Default::default()
            },
        );
        save_config_in_home(&dir, &cfg).expect("save_config");

        let statuses = list_api_provider_status_in_home(&dir).expect("list_api_provider_status");
        assert_eq!(statuses.len(), 3);

        let gemini = statuses.iter().find(|s| s.id == "gemini").expect("gemini");
        assert_eq!(gemini.api_key_env, "OMEGAZ_TEST_DEFINITELY_UNSET_KEY_999");
        assert!(!gemini.configured);
        assert_eq!(gemini.default_model.as_deref(), Some("gemini-2.5-pro"));

        let anthropic = statuses
            .iter()
            .find(|s| s.id == "anthropic")
            .expect("anthropic");
        assert_eq!(anthropic.api_key_env, "ANTHROPIC_API_KEY");

        let openai = statuses.iter().find(|s| s.id == "openai").expect("openai");
        assert_eq!(openai.api_key_env, "PATH");
        assert!(openai.configured);
        assert_eq!(
            openai.base_url.as_deref(),
            Some("https://api.example.test/v1")
        );
        assert_eq!(openai.default_model.as_deref(), Some("gpt-4.1"));

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn save_theme_and_set_active_theme_roundtrip() {
        let dir = unique_temp_dir("themes_roundtrip");

        // Initial list initializes starter themes if dir does not exist yet
        let starter = list_themes_in_home(&dir).expect("list_themes_in_home");
        assert!(dir.join("themes").exists());
        assert_eq!(starter.len(), 6);
        assert!(starter.iter().any(|t| t.id == themes::DEFAULT_THEME_ID));

        // Save a custom theme with unsanitized id and verify refreshed list
        let mut custom = starter[0].clone();
        custom.id = "My Custom Neon!".to_string();
        custom.name = "My Custom Neon".to_string();
        custom.description = "User customized neon theme".to_string();
        custom.tokens.accent = "#ff00aa".to_string();

        let after_save = save_theme_in_home(&dir, &custom).expect("save_theme_in_home");
        assert_eq!(after_save.len(), 7);
        let saved = after_save
            .iter()
            .find(|t| t.id == "my-custom-neon")
            .expect("saved custom theme");
        assert_eq!(saved.name, "My Custom Neon");
        assert_eq!(saved.tokens.accent, "#ff00aa");

        // Set active theme and verify persistence in config.toml
        let updated_cfg =
            set_active_theme_in_home(&dir, "My Custom Neon!").expect("set_active_theme_in_home");
        assert_eq!(updated_cfg.theme, "my-custom-neon");

        let reloaded_cfg = load_config_or_default(&dir).expect("reload config");
        assert_eq!(reloaded_cfg.theme, "my-custom-neon");

        // Delete custom theme and verify refreshed list
        let after_delete =
            delete_theme_in_home(&dir, "my-custom-neon").expect("delete_theme_in_home");
        assert_eq!(after_delete.len(), 6);
        assert!(!after_delete.iter().any(|t| t.id == "my-custom-neon"));

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn get_usage_summary_in_home_aggregates_profiles_and_today() {
        let dir = unique_temp_dir("usage_summary");
        std::fs::create_dir_all(&dir).expect("create temp dir");

        let empty = get_usage_summary_in_home(&dir, None).expect("empty usage summary");
        assert!(empty.daily.is_empty());
        assert!(empty.by_profile.is_empty());
        assert_eq!(empty.today_tokens, 0);
        assert_eq!(empty.today_cost_usd, 0.0);

        let company_usage = llm::Usage {
            prompt_tokens: 1_000,
            cached_tokens: 0,
            output_tokens: 500,
        };
        let company_metrics =
            TurnMetrics::new("ollama", "gemma4:12b", 120, Some(&company_usage), 0);
        record_usage_in_home(&dir, "company", &company_metrics).expect("record company");

        let personal_usage = llm::Usage {
            prompt_tokens: 2_000,
            cached_tokens: 500,
            output_tokens: 1_000,
        };
        let personal_metrics = TurnMetrics::new(
            "anthropic",
            "claude-sonnet-4",
            450,
            Some(&personal_usage),
            0,
        );
        record_usage_in_home(&dir, "personal", &personal_metrics).expect("record personal");

        let summary = get_usage_summary_in_home(&dir, Some(14)).expect("usage summary");
        assert_eq!(summary.daily.len(), 2);
        assert_eq!(summary.by_profile.len(), 2);

        let company = summary
            .by_profile
            .iter()
            .find(|p| p.profile == "company")
            .expect("company totals");
        assert_eq!(company.turns, 1);
        assert_eq!(company.total_tokens, 1_500);
        assert_eq!(company.total_cost_usd, 0.0);

        let personal = summary
            .by_profile
            .iter()
            .find(|p| p.profile == "personal")
            .expect("personal totals");
        assert_eq!(personal.turns, 1);
        assert_eq!(personal.total_tokens, 3_000);
        assert_eq!(personal.cached_tokens, 500);
        assert!(personal.total_cost_usd > 0.0);

        assert_eq!(summary.today_tokens, 4_500);
        assert!((summary.today_cost_usd - personal.total_cost_usd).abs() < 1e-9);

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn build_pending_tool_diff_preview_generates_unified_diff_for_existing_file() {
        let dir = unique_temp_dir("diff_preview");
        std::fs::create_dir_all(&dir).expect("create temp dir");
        let target_file = dir.join("sample.rs");
        std::fs::write(&target_file, "fn main() {\n    println!(\"old\");\n}\n")
            .expect("write sample file");

        let payload = serde_json::json!({
            "path": target_file.to_string_lossy(),
            "new_content": "fn main() {\n    println!(\"new\");\n}\n"
        })
        .to_string();

        let preview = build_pending_tool_diff_preview("apply_patch", &payload)
            .expect("should produce unified diff");
        assert!(preview.contains("--- a/"));
        assert!(preview.contains("+++ b/"));
        assert!(preview.contains("-    println!(\"old\");"));
        assert!(preview.contains("+    println!(\"new\");"));

        let missing_payload = serde_json::json!({
            "path": dir.join("missing.rs").to_string_lossy(),
            "new_content": "hello\n"
        })
        .to_string();
        assert!(build_pending_tool_diff_preview("apply_patch", &missing_payload).is_none());
        assert!(build_pending_tool_diff_preview("echo", "plain text").is_none());

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn stream_cancel_registry_cancels_active_request_once() {
        let registry = StreamCancelRegistry::default();
        let rx = registry.register("req-42".to_string());
        assert!(registry.cancel("req-42"));
        assert!(!registry.cancel("req-42"));
        assert!(rx.await.is_ok());
    }

    #[tokio::test]
    async fn prepare_research_prompt_chunks_local_file_with_citations() {
        let dir = unique_temp_dir("research_prompt");
        std::fs::create_dir_all(&dir).expect("create temp dir");
        let file = dir.join("notes.md");
        std::fs::write(
            &file,
            "# Hybrid RAG\nBM25 handles exact keywords.\nOllama embeddings enable semantic recall.\n",
        )
        .expect("write notes.md");

        let dto = prepare_research_prompt(
            file.to_string_lossy().into_owned(),
            Some("How does Hybrid RAG work?".to_string()),
        )
        .await
        .expect("prepare_research_prompt");

        assert_eq!(dto.chunks.len(), 1);
        assert_eq!(dto.chunks[0].id, 1);
        assert!(dto.chunks[0].excerpt.contains("BM25"));
        assert!(dto.prompt.contains("How does Hybrid RAG work?"));
        assert!(dto.prompt.contains("[1]"));

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn resolve_file_mentions_reads_truncates_and_skips_missing() {
        let dir = unique_temp_dir("file_mentions");
        std::fs::create_dir_all(dir.join("src")).expect("create src dir");
        let short_file = dir.join("src").join("small.txt");
        let long_file = dir.join("src").join("large.txt");
        std::fs::write(&short_file, "hello mention").expect("write small.txt");
        std::fs::write(&long_file, "a".repeat(MAX_MENTION_CHARS + 250)).expect("write large.txt");

        let resolved = resolve_file_mentions_in_dir(
            &dir,
            &[
                "src/small.txt".to_string(),
                "src/large.txt".to_string(),
                "src/does_not_exist.txt".to_string(),
            ],
        )
        .expect("resolve_file_mentions_in_dir");

        assert_eq!(resolved.len(), 2);
        assert_eq!(resolved[0].path, "src/small.txt");
        assert_eq!(resolved[0].content, "hello mention");
        assert!(!resolved[0].truncated);

        assert_eq!(resolved[1].path, "src/large.txt");
        assert_eq!(resolved[1].content.chars().count(), MAX_MENTION_CHARS);
        assert!(resolved[1].truncated);

        let listed = list_workspace_files_in_dir(&dir, "small", 10).expect("list_workspace_files");
        assert_eq!(listed, vec!["src/small.txt".to_string()]);

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn session_rename_search_export_and_delete_roundtrip() {
        let dir = unique_temp_dir("session_power_ops");
        config::init_config(&dir).expect("init_config");

        let sid1 =
            create_session_in_home(&dir, "personal", "Initial Draft").expect("create session 1");
        let db_path = dir.join("profiles").join("personal").join("sessions.db");
        let store = SessionStore::open(&db_path).expect("open session store");
        store
            .append_message(&sid1, Role::User, "How does Rust ownership work?")
            .expect("append user 1");
        store
            .append_message(
                &sid1,
                Role::Assistant,
                "Rust tracks ownership at compile time.",
            )
            .expect("append assistant 1");

        // Rename session 1
        rename_session_in_home(&dir, "personal", &sid1, "Rust Ownership Guide")
            .expect("rename_session");
        let listed = list_sessions_in_home(&dir, "personal").expect("list_sessions");
        assert_eq!(listed.len(), 1);
        assert_eq!(listed[0].title, "Rust Ownership Guide");

        // Search by title and by message content
        let by_title =
            search_sessions_in_home(&dir, "personal", "Ownership Guide").expect("search by title");
        assert_eq!(by_title.len(), 1);
        assert_eq!(by_title[0].id, sid1);

        let by_body =
            search_sessions_in_home(&dir, "personal", "compile time").expect("search by body");
        assert_eq!(by_body.len(), 1);
        assert_eq!(by_body[0].id, sid1);

        let no_match =
            search_sessions_in_home(&dir, "personal", "nonexistent_xyz").expect("search miss");
        assert!(no_match.is_empty());

        // Export to Markdown file under home/exports/
        let exported =
            export_session_markdown_in_home(&dir, "personal", &sid1).expect("export_session");
        assert!(exported.path.ends_with("rust-ownership-guide.md"));
        assert!(Path::new(&exported.path).is_file());
        assert!(exported.markdown.contains("# Rust Ownership Guide"));
        assert!(exported.markdown.contains("How does Rust ownership work?"));
        let disk_content = std::fs::read_to_string(&exported.path).expect("read exported md");
        assert_eq!(disk_content, exported.markdown);

        // Delete session 1
        let deleted = delete_session_in_home(&dir, "personal", &sid1).expect("delete_session");
        assert!(deleted);
        let deleted_again =
            delete_session_in_home(&dir, "personal", &sid1).expect("delete_session again");
        assert!(!deleted_again);
        assert!(
            list_sessions_in_home(&dir, "personal")
                .expect("list after delete")
                .is_empty()
        );

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn sanitize_auto_title_strips_quotes_and_truncates() {
        assert_eq!(
            sanitize_auto_title("\"Rust Async Patterns.\"\nExtra line", "fallback"),
            "Rust Async Patterns"
        );
        let long = "a".repeat(80);
        let cleaned = sanitize_auto_title(&long, "fallback");
        assert_eq!(cleaned.chars().count(), AUTO_TITLE_MAX_CHARS);
        assert_eq!(
            sanitize_auto_title("   ", "Fallback Title"),
            "Fallback Title"
        );
    }

    /// A home with a real workspace and a sandbox copy that has one changed file,
    /// plus a task pointing at it.
    fn gate_fixture(tag: &str, verify_toml: &str) -> (PathBuf, PathBuf, PathBuf, CoworkTask) {
        let home = unique_temp_dir(&format!("gate_home_{tag}"));
        let ws = unique_temp_dir(&format!("gate_ws_{tag}"));
        std::fs::create_dir_all(ws.join(".omegaz")).unwrap();
        std::fs::write(ws.join("main.txt"), "v1\n").unwrap();
        std::fs::write(ws.join(".omegaz/verify.toml"), verify_toml).unwrap();
        let mut task = seed_cowork_task(&home, &format!("cowork-gate-{tag}"), "personal");
        task.workspace = ws.display().to_string();
        let sandbox = crate::cowork_review::sandbox_for(&home, &task.id);
        task.sandbox = Some(sandbox.create(&ws).unwrap());
        let work = sandbox.work_dir();
        std::fs::write(work.join("main.txt"), "v2 from the agent\n").unwrap();
        (home, ws, work, task)
    }

    fn answer(allow: bool) -> llm::PermissionHandler {
        std::sync::Arc::new(move |_req| {
            Box::pin(async move {
                if allow {
                    llm::PermissionDecision::Allow
                } else {
                    llm::PermissionDecision::Deny("no".into())
                }
            })
        })
    }

    fn quiet() -> CoworkEmit {
        std::sync::Arc::new(|_| {})
    }

    #[tokio::test]
    async fn verification_gate_passes_fails_into_a_fix_step_and_respects_denial() {
        use omegaz_core::cowork::verify::VerificationStatus;

        // passing checks: straight to review
        let (home, ws, work, mut task) =
            gate_fixture("pass", "commands = [\"test -f main.txt\"]\n");
        let fix =
            run_verification_gate(&home, &mut task, Some(&work), &ws, answer(true), &quiet()).await;
        assert!(!fix);
        let v = task.verification.clone().unwrap();
        assert_eq!(v.status, VerificationStatus::Passed);
        assert_eq!(v.runs, 1);

        // failing checks: a fix step with the error summary, then out of attempts
        let (home, ws, work, mut task) = gate_fixture(
            "fail",
            "commands = [\"echo broken-build >&2; exit 2\"]\nmax_fix_attempts = 1\n",
        );
        let steps_before = task.plan.len();
        let fix =
            run_verification_gate(&home, &mut task, Some(&work), &ws, answer(true), &quiet()).await;
        assert!(fix, "a fix step is added");
        assert_eq!(task.plan.len(), steps_before + 1);
        let fix_step = task.plan.last().unwrap();
        assert!(fix_step.title.contains("attempt 1 of 1"));
        assert!(fix_step.detail.as_deref().unwrap().contains("broken-build"));
        assert_eq!(
            task.verification.as_ref().unwrap().status,
            VerificationStatus::Fixing
        );
        // the fix step's prompt carries the error summary
        assert!(cowork::build_step_prompt(&task, task.plan.len() - 1).contains("broken-build"));

        let fix =
            run_verification_gate(&home, &mut task, Some(&work), &ws, answer(true), &quiet()).await;
        assert!(!fix, "no attempts left");
        let v = task.verification.clone().unwrap();
        assert_eq!(v.status, VerificationStatus::Failed);
        assert_eq!(v.runs, 2);

        // the user declines the command: skipped, nothing ran
        let (home, ws, work, mut task) = gate_fixture("deny", "commands = [\"touch ran.txt\"]\n");
        let fix =
            run_verification_gate(&home, &mut task, Some(&work), &ws, answer(false), &quiet())
                .await;
        assert!(!fix);
        assert_eq!(
            task.verification.as_ref().unwrap().status,
            VerificationStatus::Skipped
        );
        assert!(!work.join("ran.txt").exists());

        // the agent editing the sandbox's verify.toml changes nothing: the real one is used
        let (home, ws, work, mut task) =
            gate_fixture("tamper", "commands = [\"exit 1\"]\nmax_fix_attempts = 0\n");
        std::fs::write(work.join(".omegaz/verify.toml"), "commands = [\"true\"]\n").unwrap();
        run_verification_gate(&home, &mut task, Some(&work), &ws, answer(true), &quiet()).await;
        assert_eq!(
            task.verification.as_ref().unwrap().status,
            VerificationStatus::Failed
        );

        // no sandbox: nothing to verify
        let (home, ws, _work, mut task) = gate_fixture("nosandbox", "commands = [\"exit 1\"]\n");
        assert!(!run_verification_gate(&home, &mut task, None, &ws, answer(true), &quiet()).await);
        assert!(task.verification.is_none());
    }

    fn seed_cowork_task(dir: &Path, id: &str, profile: &str) -> CoworkTask {
        let now = now_unix_secs();
        let task = CoworkTask {
            id: id.to_string(),
            profile: profile.to_string(),
            goal: "Refactor database layer".to_string(),
            workspace: dir.display().to_string(),
            constraints: "Do not break public API".to_string(),
            attachments: Vec::new(),
            provider: "agy-cli".to_string(),
            model: "auto".to_string(),
            autonomy: CoworkAutonomy::Sandbox,
            permission_level: Default::default(),
            status: TaskStatus::AwaitingPlanApproval,
            plan: build_cowork_steps(vec![
                "Audit existing queries".to_string(),
                "Migrate to sqlx".to_string(),
            ]),
            steering: Vec::new(),
            summary: None,
            effort: None,
            sandbox_disabled: false,
            sandbox: None,
            review_log: Vec::new(),
            verification: None,
            user_edited: Vec::new(),
            created_at: now,
            updated_at: now,
        };
        let store = open_cowork_store(dir).expect("open cowork store");
        store.upsert_task(&task).expect("seed cowork task");
        task
    }

    #[test]
    fn cowork_update_plan_replaces_and_reorders_steps() {
        let dir = unique_temp_dir("cowork_update_plan");
        config::init_config(&dir).expect("init_config");
        let seeded = seed_cowork_task(&dir, "cowork-plan-1", "personal");

        let updated = update_cowork_plan_in_home(
            &dir,
            &seeded.id,
            vec![
                "  Inspect schema  ".to_string(),
                "".to_string(),
                "Write sqlx queries".to_string(),
                "Run integration tests".to_string(),
            ],
        )
        .expect("update_cowork_plan_in_home");

        assert_eq!(updated.plan.len(), 3);
        assert_eq!(updated.plan[0].id, "step-1");
        assert_eq!(updated.plan[0].title, "Inspect schema");
        assert_eq!(updated.plan[1].title, "Write sqlx queries");
        assert_eq!(updated.plan[2].title, "Run integration tests");
        assert!(updated.plan.iter().all(|s| s.status == StepStatus::Pending));

        let err = update_cowork_plan_in_home(&dir, &seeded.id, vec!["   ".to_string()]);
        assert!(err.is_err());

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn cowork_update_plan_redacts_secrets_in_step_titles() {
        let dir = unique_temp_dir("cowork_plan_redact");
        config::init_config(&dir).expect("init_config");
        let seeded = seed_cowork_task(&dir, "cowork-plan-redact", "personal");

        let updated = update_cowork_plan_in_home(
            &dir,
            &seeded.id,
            vec![
                "Call the API with sk-ant-abcdefghijklmnopqrstuvwxyz".to_string(),
                "Log in with password=hunter2hunter2".to_string(),
            ],
        )
        .expect("update_cowork_plan_in_home");

        let titles: Vec<&str> = updated.plan.iter().map(|s| s.title.as_str()).collect();
        assert!(
            titles
                .iter()
                .all(|t| !t.contains("abcdefghijklmnop") && !t.contains("hunter2"))
        );
        assert!(titles.iter().all(|t| t.contains("[REDACTED]")));
        // what is stored is what later step prompts are built from
        let prompt = cowork::build_step_prompt(&updated, 0);
        assert!(!prompt.contains("abcdefghijklmnop"));

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn cowork_steer_appends_and_redacts_secrets() {
        let dir = unique_temp_dir("cowork_steer");
        config::init_config(&dir).expect("init_config");
        let seeded = seed_cowork_task(&dir, "cowork-steer-1", "personal");

        let steered = steer_cowork_task_in_home(
            &dir,
            &seeded.id,
            "  use sqlx not postgres crate, token sk-1234567890abcdefghijklmnop  ",
        )
        .expect("steer_cowork_task_in_home");

        assert_eq!(steered.steering.len(), 1);
        assert!(steered.steering[0].contains("use sqlx not postgres crate"));
        assert!(!steered.steering[0].contains("sk-1234567890abcdefghijklmnop"));

        let empty_err = steer_cowork_task_in_home(&dir, &seeded.id, "   ");
        assert!(empty_err.is_err());

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn cowork_set_status_and_delete_roundtrip() {
        let dir = unique_temp_dir("cowork_status_delete");
        config::init_config(&dir).expect("init_config");
        let seeded = seed_cowork_task(&dir, "cowork-status-1", "personal");

        let paused =
            set_cowork_status_in_home(&dir, &seeded.id, TaskStatus::Paused).expect("set paused");
        assert_eq!(paused.status, TaskStatus::Paused);

        let done = set_cowork_status_in_home(&dir, &seeded.id, TaskStatus::Done).expect("set done");
        assert_eq!(done.status, TaskStatus::Done);

        let listed = list_cowork_tasks_in_home(&dir, "personal").expect("list cowork tasks");
        assert_eq!(listed.len(), 1);
        assert_eq!(listed[0].status, TaskStatus::Done);

        let deleted = delete_cowork_task_in_home(&dir, &seeded.id).expect("delete cowork task");
        assert!(deleted);
        let deleted_again =
            delete_cowork_task_in_home(&dir, &seeded.id).expect("delete cowork task again");
        assert!(!deleted_again);
        assert!(
            list_cowork_tasks_in_home(&dir, "personal")
                .expect("list after delete")
                .is_empty()
        );

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn chat_file_tools_refuse_too_broad_folders() {
        assert!(chat_workspace_dir(Some("/")).is_err());
        let project = unique_temp_dir("chat_ws");
        std::fs::create_dir_all(&project).unwrap();
        let resolved = chat_workspace_dir(Some(&project.display().to_string())).unwrap();
        assert_eq!(resolved, project.canonicalize().unwrap());
        // autocomplete degrades to no suggestions instead of an error
        assert_eq!(
            list_workspace_files("x".into(), None, Some("/".into())).unwrap(),
            Vec::<String>::new()
        );
        let _ = std::fs::remove_dir_all(&project);
    }

    #[test]
    fn get_current_workspace_returns_non_empty_path() {
        let cwd = get_current_workspace().expect("get_current_workspace");
        assert!(!cwd.trim().is_empty());
        assert!(Path::new(&cwd).exists());
    }

    #[test]
    fn resolve_workspace_root_walks_up_to_git_root() {
        let base = std::env::temp_dir().join(format!(
            "omegaz-ws-root-test-{}",
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let nested = base.join("apps/desktop/src-tauri");
        std::fs::create_dir_all(&nested).expect("create nested dirs");
        std::fs::create_dir_all(base.join(".git")).expect("create .git dir");

        assert_eq!(resolve_workspace_root(&nested), base.as_path());

        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn resolve_workspace_root_supports_git_file() {
        let base = std::env::temp_dir().join(format!(
            "omegaz-ws-root-file-test-{}",
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let nested = base.join("apps/desktop/src-tauri");
        std::fs::create_dir_all(&nested).expect("create nested dirs");
        std::fs::write(base.join(".git"), "gitdir: ../.git/worktrees/wt\n")
            .expect("create .git file");

        assert_eq!(resolve_workspace_root(&nested), base.as_path());

        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn effort_override_deserialization_and_resolution() {
        let snake_req: AskRequestDto = serde_json::from_str(
            r#"{
                "profile": "personal",
                "effort_override": "high",
                "messages": [{ "role": "user", "content": "hi" }]
            }"#,
        )
        .expect("snake_case AskRequestDto");
        assert_eq!(snake_req.effort_override.as_deref(), Some("high"));

        let camel_req: AskRequestDto = serde_json::from_str(
            r#"{
                "profile": "personal",
                "effortOverride": "xhigh",
                "messages": [{ "role": "user", "content": "hi" }]
            }"#,
        )
        .expect("camelCase AskRequestDto");
        assert_eq!(camel_req.effort_override.as_deref(), Some("xhigh"));

        let cowork_req: CreateCoworkTaskDto = serde_json::from_str(
            r#"{
                "profile": "personal",
                "goal": "Ship feature",
                "effort": "max"
            }"#,
        )
        .expect("CreateCoworkTaskDto with effort");
        assert_eq!(cowork_req.effort.as_deref(), Some("max"));

        assert_eq!(normalize_effort_override(None), None);
        assert_eq!(normalize_effort_override(Some("  ")), None);
        assert_eq!(normalize_effort_override(Some("auto")), None);
        assert_eq!(normalize_effort_override(Some("AUTO")), None);
        assert_eq!(
            normalize_effort_override(Some(" medium ")).as_deref(),
            Some("medium")
        );

        let mut cfg = Config::default_template();
        cfg.providers.insert(
            "claude-code".to_string(),
            ProviderSettings {
                effort: Some("low".to_string()),
                ..Default::default()
            },
        );

        let overridden = resolve_effective_provider_settings(&cfg, "claude-code", Some("high"))
            .expect("overridden settings");
        assert_eq!(overridden.effort.as_deref(), Some("high"));

        let auto_keeps_base =
            resolve_effective_provider_settings(&cfg, "claude-code", Some("auto"))
                .expect("base settings");
        assert_eq!(auto_keeps_base.effort.as_deref(), Some("low"));

        let missing_provider_overridden =
            resolve_effective_provider_settings(&cfg, "agy-cli", Some("max"))
                .expect("default settings with effort");
        assert_eq!(missing_provider_overridden.effort.as_deref(), Some("max"));

        assert!(resolve_effective_provider_settings(&cfg, "agy-cli", Some("auto")).is_none());
    }
}
