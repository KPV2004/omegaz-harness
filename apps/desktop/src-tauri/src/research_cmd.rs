//! Deep research from the desktop app: runs the Planner → Workers → Critic pipeline
//! (`omegaz_core::research::pipeline`) with live progress, and saves reports to the
//! profile's knowledge folder so RAG can find them in later chats.

use std::path::{Path, PathBuf};
use std::time::Instant;

use omegaz_core::config::{self, PrivacyLevel};
use omegaz_core::learning::slugify;
use omegaz_core::llm;
use omegaz_core::observability::{self, TurnMetrics};
use omegaz_core::privacy;
use omegaz_core::research::pipeline::{
    DeepResearch, PipelineConfig, ResearchEvent, ResearchReport, WebPages, report_to_knowledge_note,
};
use omegaz_core::research::search;
use omegaz_core::usage::utc_date_from_unix_secs;
use serde::{Deserialize, Serialize};

use crate::commands::{
    load_config_or_default, now_unix_secs, record_usage_in_home,
    resolve_effective_provider_settings, resolve_profile_from_config,
};

fn home() -> Result<PathBuf, String> {
    config::omegaz_home().map_err(|e| e.to_string())
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DeepResearchRequest {
    #[serde(default)]
    pub profile: String,
    pub question: String,
    #[serde(default)]
    pub provider_override: Option<String>,
    #[serde(default)]
    pub model_override: Option<String>,
    #[serde(default)]
    pub attachments: Vec<crate::attachments::AttachmentDto>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DeepResearchResult {
    pub report: ResearchReport,
    pub search_provider: String,
    pub provider: String,
    pub model: String,
    pub duration_ms: u64,
    /// API keys, tokens or passwords removed from the question before it was sent
    pub redactions: usize,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ResearchStatus {
    /// the search provider that would be used, if any
    pub search_provider: Option<String>,
    /// why research can't run yet (setup hint), when it can't
    pub problem: Option<String>,
}

/// Which search provider deep research would use, or what is missing.
#[tauri::command]
pub fn research_status() -> Result<ResearchStatus, String> {
    let cfg = load_config_or_default(&home()?)?;
    Ok(match search::resolve_search_provider(&cfg.research) {
        Ok(Some(p)) => ResearchStatus {
            search_provider: Some(p.id().to_string()),
            problem: None,
        },
        Ok(None) => ResearchStatus {
            search_provider: None,
            problem: Some(disabled_hint()),
        },
        Err(e) => ResearchStatus {
            search_provider: None,
            problem: Some(format!("{e:#}")),
        },
    })
}

fn disabled_hint() -> String {
    "Web search is disabled in config.toml ([research] search_provider = \"none\").".to_string()
}

#[tauri::command]
pub async fn deep_research(
    req: DeepResearchRequest,
    on_event: tauri::ipc::Channel<ResearchEvent>,
) -> Result<DeepResearchResult, String> {
    let home = home()?;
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
    // web search sends the question's search queries to a third party
    if matches!(profile.privacy, PrivacyLevel::Strict) {
        return Err(format!(
            "Profile \"{active_name}\" is strict, and deep research sends search queries to a web search service. Use a standard profile for web research."
        ));
    }

    let question = req.question.trim();
    if question.is_empty() && req.attachments.is_empty() {
        return Err("Ask a question to research.".to_string());
    }
    let (redacted_question, redactions) = privacy::redact_secrets(question);
    let mut question = if redacted_question.trim().is_empty() {
        "Summarize the attached files and images with citations.".to_string()
    } else {
        redacted_question
    };

    let is_cli_agent = llm::provider_runs_own_tools(&profile.provider);
    let mut local_chunks: Vec<omegaz_core::research::CitationChunk> = Vec::new();
    let mut images: Vec<llm::MessageImage> = Vec::new();
    for att in &req.attachments {
        if att.is_image() {
            let path = crate::attachments::resolve_attachment_path(&home, &active_name, att)?;
            if is_cli_agent {
                question.push_str(&format!(
                    "\n[Attached image: {} — {}]",
                    att.name,
                    path.display()
                ));
            } else {
                let data = crate::attachments::read_attachment_base64(&home, &active_name, att)?;
                let media_type = if att.mime.starts_with("image/") {
                    att.mime.clone()
                } else {
                    "image/png".to_string()
                };
                images.push(llm::MessageImage {
                    media_type,
                    data_base64: data,
                });
                question.push_str(&format!("\n[Attached image: {}]", att.name));
            }
        } else {
            let path = crate::attachments::resolve_attachment_path(&home, &active_name, att)?;
            let chunks = omegaz_core::research::chunk_any_local_file(&path, 1_600)
                .map_err(|e| format!("failed to read '{}': {e:#}", att.name))?;
            for mut chunk in chunks {
                chunk.id = local_chunks.len() + 1;
                local_chunks.push(chunk);
            }
            if is_cli_agent {
                question.push_str(&format!(
                    "\n[Attached file: {} — {}]",
                    att.name,
                    path.display()
                ));
            } else {
                question.push_str(&format!("\n[Attached file: {}]", att.name));
            }
        }
    }

    let search = search::resolve_search_provider(&cfg.research)
        .map_err(|e| format!("{e:#}"))?
        .ok_or_else(disabled_hint)?;
    let settings = resolve_effective_provider_settings(&cfg, &profile.provider, None);
    let provider = llm::create_provider_in_dir(&profile, settings.as_ref(), None)
        .map_err(|e| e.to_string())?;

    let started = Instant::now();
    let research = DeepResearch::new(
        provider.as_ref(),
        search.as_ref(),
        &WebPages,
        PipelineConfig::default(),
    )
    .with_local_sources(local_chunks)
    .with_images(images);
    let progress = move |event: ResearchEvent| {
        let _ = on_event.send(event);
    };
    let report = research
        .run(&question, &progress)
        .await
        .map_err(|e| format!("{e:#}"))?;
    let duration_ms = started.elapsed().as_millis() as u64;

    let metrics = TurnMetrics::new(
        &profile.provider,
        &profile.model,
        duration_ms,
        research.usage().as_ref(),
        redactions,
    );
    observability::log_turn_metrics(&metrics);
    if let Err(err) = record_usage_in_home(&home, &active_name, &metrics) {
        tracing::warn!("Failed to record deep research usage: {err}");
    }

    Ok(DeepResearchResult {
        report,
        search_provider: search.id().to_string(),
        provider: profile.provider,
        model: profile.model,
        duration_ms,
        redactions,
    })
}

/// Saves a report as a Markdown note (with front matter) in the profile's knowledge
/// folder; returns the file path. Knowledge search picks it up on its next index.
#[tauri::command]
pub fn save_research_to_knowledge(
    profile: String,
    report: ResearchReport,
) -> Result<String, String> {
    let home = home()?;
    let cfg = load_config_or_default(&home)?;
    let (_, profile_cfg) = resolve_profile_from_config(&cfg, &profile)?;
    let root = home.join(&profile_cfg.knowledge_dir);
    let saved = save_note(
        &root.join("research"),
        &report,
        &utc_date_from_unix_secs(now_unix_secs()),
    )?;
    // keep the knowledge index listing the new report
    if let Err(e) = omegaz_core::rag::wiki_index::refresh_index(&root) {
        tracing::warn!("updating the knowledge index failed: {e:#}");
    }
    Ok(saved.display().to_string())
}

fn save_note(dir: &Path, report: &ResearchReport, date: &str) -> Result<PathBuf, String> {
    std::fs::create_dir_all(dir).map_err(|e| format!("can't create {}: {e}", dir.display()))?;
    let slug: String = slugify(&report.question).chars().take(60).collect();
    let base = format!(
        "{date}-{}",
        if slug.is_empty() { "research" } else { &slug }
    );
    let mut path = dir.join(format!("{base}.md"));
    let mut n = 2;
    while path.exists() {
        path = dir.join(format!("{base}-{n}.md"));
        n += 1;
    }
    std::fs::write(&path, report_to_knowledge_note(report, date))
        .map_err(|e| format!("can't write {}: {e}", path.display()))?;
    Ok(path)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn notes_get_dated_names_and_never_overwrite() {
        let dir = std::env::temp_dir().join(format!(
            "omegaz-research-notes-{}",
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let report = ResearchReport {
            question: "What is WASI?".into(),
            markdown: "WASI is… [1]".into(),
            sub_questions: Vec::new(),
            sources: Vec::new(),
            evidence_count: 0,
            critic_rounds: 0,
            open_gaps: Vec::new(),
            warnings: Vec::new(),
        };
        let first = save_note(&dir, &report, "2026-12-13").unwrap();
        let second = save_note(&dir, &report, "2026-12-13").unwrap();
        assert!(
            first
                .file_name()
                .unwrap()
                .to_string_lossy()
                .starts_with("2026-12-13-")
        );
        assert_ne!(first, second);
        let text = std::fs::read_to_string(&first).unwrap();
        assert!(text.starts_with("---\ntitle: \"What is WASI?\""));
        let _ = std::fs::remove_dir_all(&dir);
    }
}
