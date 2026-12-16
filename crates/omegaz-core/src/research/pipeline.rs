//! Deep research: Planner → parallel Workers → Evidence graph → Critic → Report.
//!
//! 1. **Planner** splits the question into 3–6 sub-questions, each with search queries.
//! 2. **Workers** (one per sub-question, run concurrently, each with its own context)
//!    search, read the top pages as clean Markdown, keep the most relevant chunks and ask
//!    the model for claims backed by a specific chunk → [`EvidenceNugget`]s.
//! 3. **Evidence graph**: nuggets merged, sources de-duplicated by URL + text, every
//!    claim tied to the chunk it came from.
//! 4. **Critic** looks for gaps and unsupported areas; if any, it asks for more searches
//!    (at most `max_critic_rounds` rounds) before the report is written.
//! 5. **Report**: the model writes Markdown with inline `[n]` citations from the evidence
//!    only; the source list is built here (not by the model), and citations pointing at
//!    unknown sources are reported as warnings.

use std::collections::{HashMap, HashSet};
use std::sync::Mutex;

use anyhow::Result;
use async_trait::async_trait;
use futures_util::future::join_all;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::CitationChunk;
use super::search::{SearchHit, SearchProvider};
use crate::llm::{LlmProvider, Message, Role, Usage};

#[derive(Debug, Clone)]
pub struct PipelineConfig {
    pub max_sub_questions: usize,
    pub queries_per_sub_question: usize,
    pub results_per_query: usize,
    pub pages_per_sub_question: usize,
    /// chunks given to a worker's extraction call (the most relevant ones)
    pub chunks_per_worker: usize,
    pub chunk_chars: usize,
    pub max_claims_per_worker: usize,
    pub max_critic_rounds: usize,
}

impl Default for PipelineConfig {
    fn default() -> Self {
        Self {
            max_sub_questions: 6,
            queries_per_sub_question: 2,
            results_per_query: 4,
            pages_per_sub_question: 3,
            chunks_per_worker: 8,
            chunk_chars: 1_500,
            max_claims_per_worker: 8,
            max_critic_rounds: 2,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SubQuestion {
    pub id: usize,
    pub question: String,
    pub queries: Vec<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SourceKind {
    /// a page read in full
    WebPage,
    /// only the search result snippet (the page couldn't be read)
    SearchSnippet,
    /// a local file or PDF attached by the user
    LocalFile,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct EvidenceNugget {
    pub sub_question_id: usize,
    pub claim: String,
    pub chunk: CitationChunk,
    pub source_kind: SourceKind,
}

/// A numbered source of the final report.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReportSource {
    pub number: usize,
    pub url: String,
    pub title: String,
    pub excerpt: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ResearchReport {
    pub question: String,
    /// the report, including a generated `## Sources` section
    pub markdown: String,
    pub sub_questions: Vec<SubQuestion>,
    pub sources: Vec<ReportSource>,
    pub evidence_count: usize,
    pub critic_rounds: usize,
    /// gaps the critic still saw when the rounds ran out
    pub open_gaps: Vec<String>,
    pub warnings: Vec<String>,
}

/// What the pipeline is doing, for live progress in the UI.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum ResearchEvent {
    #[serde(rename_all = "camelCase")]
    Planned {
        sub_questions: Vec<SubQuestion>,
    },
    #[serde(rename_all = "camelCase")]
    Searching {
        sub_question_id: usize,
        query: String,
    },
    #[serde(rename_all = "camelCase")]
    Reading {
        sub_question_id: usize,
        url: String,
    },
    #[serde(rename_all = "camelCase")]
    Extracted {
        sub_question_id: usize,
        claims: usize,
    },
    #[serde(rename_all = "camelCase")]
    Critic {
        round: usize,
        gaps: Vec<String>,
    },
    /// the critic's gaps, as new sub-questions about to be researched
    #[serde(rename_all = "camelCase")]
    FollowUp {
        sub_questions: Vec<SubQuestion>,
    },
    Writing,
    Warning {
        message: String,
    },
}

/// Fetches a page as citation chunks. The real one reads the web
/// ([`super::fetch_url_chunks`]); tests use canned pages.
#[async_trait]
pub trait PageSource: Send + Sync {
    async fn fetch(&self, url: &str, max_chars: usize) -> Result<Vec<CitationChunk>>;
}

pub struct WebPages;

#[async_trait]
impl PageSource for WebPages {
    async fn fetch(&self, url: &str, max_chars: usize) -> Result<Vec<CitationChunk>> {
        super::fetch_url_chunks(url, max_chars).await
    }
}

pub type ProgressFn<'a> = &'a (dyn Fn(ResearchEvent) + Send + Sync);

pub struct DeepResearch<'a> {
    pub llm: &'a dyn LlmProvider,
    pub search: &'a dyn SearchProvider,
    pub pages: &'a dyn PageSource,
    pub config: PipelineConfig,
    local_chunks: Vec<CitationChunk>,
    images: Vec<crate::llm::MessageImage>,
    usage: Mutex<Option<Usage>>,
}

impl<'a> DeepResearch<'a> {
    pub fn new(
        llm: &'a dyn LlmProvider,
        search: &'a dyn SearchProvider,
        pages: &'a dyn PageSource,
        config: PipelineConfig,
    ) -> Self {
        Self {
            llm,
            search,
            pages,
            config,
            local_chunks: Vec::new(),
            images: Vec::new(),
            usage: Mutex::new(None),
        }
    }

    /// Local files/PDFs attached to the question, treated as extra pre-fetched sources.
    pub fn with_local_sources(mut self, chunks: Vec<CitationChunk>) -> Self {
        self.local_chunks = chunks;
        self
    }

    /// Vision images attached to the question, sent with every model call.
    pub fn with_images(mut self, images: Vec<crate::llm::MessageImage>) -> Self {
        self.images = images;
        self
    }

    /// Token usage of every model call made so far.
    pub fn usage(&self) -> Option<Usage> {
        self.usage.lock().ok().and_then(|u| u.clone())
    }

    pub async fn run(&self, question: &str, progress: ProgressFn<'_>) -> Result<ResearchReport> {
        let question = question.trim();
        let mut warnings = Vec::new();
        let warn = |warnings: &mut Vec<String>, msg: String| {
            progress(ResearchEvent::Warning {
                message: msg.clone(),
            });
            warnings.push(msg);
        };

        let mut sub_questions = self.plan(question).await;
        progress(ResearchEvent::Planned {
            sub_questions: sub_questions.clone(),
        });

        let mut evidence = self
            .run_workers(&sub_questions, progress, &mut warnings)
            .await;

        let mut critic_rounds = 0;
        let mut open_gaps = Vec::new();
        while critic_rounds < self.config.max_critic_rounds {
            let gaps = self.critique(question, &sub_questions, &evidence).await;
            critic_rounds += 1;
            progress(ResearchEvent::Critic {
                round: critic_rounds,
                gaps: gaps.iter().map(|g| g.question.clone()).collect(),
            });
            if gaps.is_empty() {
                open_gaps.clear();
                break;
            }
            open_gaps = gaps.iter().map(|g| g.question.clone()).collect();
            if critic_rounds == self.config.max_critic_rounds {
                break;
            }
            let next_id = sub_questions.iter().map(|s| s.id).max().unwrap_or(0) + 1;
            let follow_ups: Vec<SubQuestion> = gaps
                .into_iter()
                .enumerate()
                .map(|(i, mut g)| {
                    g.id = next_id + i;
                    g
                })
                .collect();
            progress(ResearchEvent::FollowUp {
                sub_questions: follow_ups.clone(),
            });
            let more = self.run_workers(&follow_ups, progress, &mut warnings).await;
            evidence.extend(more);
            sub_questions.extend(follow_ups);
        }

        let (sources, numbered) = build_evidence_graph(&evidence);
        progress(ResearchEvent::Writing);
        let markdown = if sources.is_empty() {
            warn(
                &mut warnings,
                "No usable sources were found, so there is no report to write.".to_string(),
            );
            format!(
                "# {question}\n\nI couldn't find sources that answer this. Try rephrasing the question or check the search provider setup."
            )
        } else {
            let body = self.write_report(question, &sources, &numbered).await?;
            for n in unknown_citations(&body, sources.len()) {
                warn(
                    &mut warnings,
                    format!("The report cites [{n}], which is not one of the sources."),
                );
            }
            format!("{}\n\n{}", body.trim(), sources_section(&sources))
        };

        Ok(ResearchReport {
            question: question.to_string(),
            markdown,
            sub_questions,
            sources,
            evidence_count: evidence.len(),
            critic_rounds,
            open_gaps,
            warnings,
        })
    }

    async fn ask(&self, system: &str, prompt: String) -> Result<String> {
        let reply = self
            .llm
            .chat(
                system,
                &[Message {
                    role: Role::User,
                    content: prompt,
                    images: self.images.clone(),
                }],
            )
            .await?;
        if let (Some(u), Ok(mut total)) = (reply.usage, self.usage.lock()) {
            match total.as_mut() {
                Some(t) => {
                    t.prompt_tokens = t.prompt_tokens.saturating_add(u.prompt_tokens);
                    t.output_tokens = t.output_tokens.saturating_add(u.output_tokens);
                    t.cached_tokens = t.cached_tokens.saturating_add(u.cached_tokens);
                }
                None => *total = Some(u),
            }
        }
        Ok(reply.text)
    }

    /// Sub-questions from the model, or the question itself when planning fails.
    async fn plan(&self, question: &str) -> Vec<SubQuestion> {
        let max = self.config.max_sub_questions.clamp(1, 8);
        let prompt = format!(
            "Break this research question into 3 to {max} sub-questions that together answer it. \
             For each, give 1 to {q} short web search queries.\n\n\
             Question: {question}\n\n\
             Reply with JSON only:\n\
             {{\"sub_questions\": [{{\"question\": \"...\", \"queries\": [\"...\"]}}]}}",
            q = self.config.queries_per_sub_question.max(1)
        );
        let parsed = self
            .ask("You plan web research. Reply with JSON only.", prompt)
            .await
            .ok()
            .and_then(|t| extract_json(&t))
            .map(|v| parse_sub_questions(&v, max, self.config.queries_per_sub_question))
            .unwrap_or_default();
        if parsed.is_empty() {
            vec![SubQuestion {
                id: 1,
                question: question.to_string(),
                queries: vec![question.to_string()],
            }]
        } else {
            parsed
        }
    }

    async fn run_workers(
        &self,
        sub_questions: &[SubQuestion],
        progress: ProgressFn<'_>,
        warnings: &mut Vec<String>,
    ) -> Vec<EvidenceNugget> {
        let results = join_all(sub_questions.iter().map(|sq| self.work(sq, progress))).await;
        let mut evidence = Vec::new();
        for (nuggets, worker_warnings) in results {
            evidence.extend(nuggets);
            warnings.extend(worker_warnings);
        }
        evidence
    }

    /// One worker: search → read → pick relevant chunks → extract supported claims.
    async fn work(
        &self,
        sq: &SubQuestion,
        progress: ProgressFn<'_>,
    ) -> (Vec<EvidenceNugget>, Vec<String>) {
        let mut warnings = Vec::new();
        let mut warn = |msg: String| {
            progress(ResearchEvent::Warning {
                message: msg.clone(),
            });
            warnings.push(msg);
        };

        let mut hits: Vec<SearchHit> = Vec::new();
        for query in sq
            .queries
            .iter()
            .take(self.config.queries_per_sub_question.max(1))
        {
            progress(ResearchEvent::Searching {
                sub_question_id: sq.id,
                query: query.clone(),
            });
            match self
                .search
                .search(query, self.config.results_per_query)
                .await
            {
                Ok(found) => {
                    for h in found {
                        if !hits.iter().any(|x| x.url == h.url) {
                            hits.push(h);
                        }
                    }
                }
                Err(e) => warn(format!("Search \"{query}\" failed: {e:#}")),
            }
        }

        let mut candidates: Vec<(CitationChunk, SourceKind)> = Vec::new();
        for hit in hits.iter().take(self.config.pages_per_sub_question) {
            progress(ResearchEvent::Reading {
                sub_question_id: sq.id,
                url: hit.url.clone(),
            });
            match self.pages.fetch(&hit.url, self.config.chunk_chars).await {
                Ok(chunks) if !chunks.is_empty() => {
                    candidates.extend(chunks.into_iter().map(|c| (c, SourceKind::WebPage)))
                }
                Ok(_) | Err(_) => {
                    if !hit.snippet.is_empty() {
                        candidates.push((
                            CitationChunk {
                                id: 0,
                                source: hit.url.clone(),
                                location: hit.title.clone(),
                                excerpt: hit.snippet.clone(),
                            },
                            SourceKind::SearchSnippet,
                        ));
                    }
                }
            }
        }
        let mut picked = if self.local_chunks.is_empty() {
            pick_relevant(&sq.question, candidates, self.config.chunks_per_worker)
        } else {
            // Always give local attachments a fair slot, then fill with web sources.
            let local_cap = (self.config.chunks_per_worker / 2).max(1);
            let local_candidates: Vec<_> = self
                .local_chunks
                .iter()
                .cloned()
                .map(|c| (c, SourceKind::LocalFile))
                .collect();
            let mut selected = pick_relevant(&sq.question, local_candidates, local_cap);
            let remaining = self.config.chunks_per_worker.saturating_sub(selected.len());
            if remaining > 0 {
                selected.extend(pick_relevant(&sq.question, candidates, remaining));
            }
            selected
        };
        // Drop duplicate chunks so local and web sources don't repeat the same text.
        picked.dedup_by(|a, b| a.0.source == b.0.source && a.0.excerpt == b.0.excerpt);
        if picked.is_empty() {
            progress(ResearchEvent::Extracted {
                sub_question_id: sq.id,
                claims: 0,
            });
            return (Vec::new(), warnings);
        }

        let mut prompt = format!("Sub-question: {}\n\nSources:\n", sq.question);
        for (i, (chunk, _)) in picked.iter().enumerate() {
            prompt.push_str(&format!(
                "[{}] {} ({})\n{}\n\n",
                i + 1,
                chunk.source,
                chunk.location,
                chunk.excerpt
            ));
        }
        prompt.push_str(&format!(
            "List up to {} factual claims that answer the sub-question, each directly supported \
             by the text of one source above. Do not add anything the sources don't say.\n\
             Reply with JSON only: [{{\"claim\": \"...\", \"source\": 1}}]",
            self.config.max_claims_per_worker
        ));
        let reply = match self
            .ask(
                "You extract evidence from sources. Reply with JSON only.",
                prompt,
            )
            .await
        {
            Ok(r) => r,
            Err(e) => {
                warn(format!("Reading for \"{}\" failed: {e:#}", sq.question));
                return (Vec::new(), warnings);
            }
        };
        let nuggets: Vec<EvidenceNugget> = extract_json(&reply)
            .and_then(|v| v.as_array().cloned())
            .unwrap_or_default()
            .iter()
            .filter_map(|item| {
                let claim = item.get("claim")?.as_str()?.trim().to_string();
                let n = item.get("source").and_then(as_index)?;
                let (chunk, kind) = picked.get(n.checked_sub(1)?)?;
                (!claim.is_empty()).then(|| EvidenceNugget {
                    sub_question_id: sq.id,
                    claim,
                    chunk: chunk.clone(),
                    source_kind: *kind,
                })
            })
            .take(self.config.max_claims_per_worker)
            .collect();
        progress(ResearchEvent::Extracted {
            sub_question_id: sq.id,
            claims: nuggets.len(),
        });
        (nuggets, warnings)
    }

    /// Gaps worth another search round; empty when the evidence covers the question.
    async fn critique(
        &self,
        question: &str,
        sub_questions: &[SubQuestion],
        evidence: &[EvidenceNugget],
    ) -> Vec<SubQuestion> {
        let mut prompt = format!("Research question: {question}\n\nSub-questions and evidence:\n");
        for sq in sub_questions {
            prompt.push_str(&format!("- {}\n", sq.question));
            let claims: Vec<&EvidenceNugget> = evidence
                .iter()
                .filter(|e| e.sub_question_id == sq.id)
                .collect();
            if claims.is_empty() {
                prompt.push_str("  (no evidence found)\n");
            }
            for e in claims {
                prompt.push_str(&format!("  * {} — {}\n", e.claim, e.chunk.source));
            }
        }
        prompt.push_str(
            "\nWhat important part of the question is still unanswered or only weakly \
             supported? Give at most 3 gaps, each with 1-2 search queries. If the evidence is \
             enough, return an empty list.\n\
             Reply with JSON only: {\"gaps\": [{\"question\": \"...\", \"queries\": [\"...\"]}]}",
        );
        self.ask(
            "You review research evidence for gaps. Reply with JSON only.",
            prompt,
        )
        .await
        .ok()
        .and_then(|t| extract_json(&t))
        .map(|v| {
            let list = v.get("gaps").cloned().unwrap_or(v);
            parse_sub_questions(
                &serde_json::json!({ "sub_questions": list }),
                3,
                self.config.queries_per_sub_question,
            )
        })
        .unwrap_or_default()
    }

    async fn write_report(
        &self,
        question: &str,
        sources: &[ReportSource],
        numbered: &[(usize, String)],
    ) -> Result<String> {
        let mut prompt = format!("Question: {question}\n\nEvidence (claim — source number):\n");
        for (n, claim) in numbered {
            prompt.push_str(&format!("- {claim} [{n}]\n"));
        }
        prompt.push_str("\nSources:\n");
        for s in sources {
            prompt.push_str(&format!(
                "[{}] {} — {}\n{}\n\n",
                s.number, s.title, s.url, s.excerpt
            ));
        }
        prompt.push_str(
            "Write a clear research report in Markdown that answers the question, using ONLY \
             this evidence. Start with a short direct answer, then sections as needed. Cite \
             every factual sentence inline with the source numbers, like [1] or [2][3]. Say \
             plainly where the evidence is thin or sources disagree. Do not write a sources \
             or references list: it is added for you.",
        );
        self.ask(
            "You are a careful research writer. You only state what the given sources support.",
            prompt,
        )
        .await
    }
}

/// Unique sources (by URL + excerpt) numbered from 1, and each claim with its source number.
fn build_evidence_graph(evidence: &[EvidenceNugget]) -> (Vec<ReportSource>, Vec<(usize, String)>) {
    let mut index: HashMap<(String, String), usize> = HashMap::new();
    let mut sources: Vec<ReportSource> = Vec::new();
    let mut numbered = Vec::new();
    let mut seen_claims = HashSet::new();
    for e in evidence {
        let key = (e.chunk.source.clone(), e.chunk.excerpt.clone());
        let n = *index.entry(key).or_insert_with(|| {
            sources.push(ReportSource {
                number: sources.len() + 1,
                url: e.chunk.source.clone(),
                title: e.chunk.location.clone(),
                excerpt: e.chunk.excerpt.chars().take(1_200).collect(),
            });
            sources.len()
        });
        if seen_claims.insert((n, e.claim.to_lowercase())) {
            numbered.push((n, e.claim.clone()));
        }
    }
    (sources, numbered)
}

fn sources_section(sources: &[ReportSource]) -> String {
    let mut out = String::from("## Sources\n");
    for s in sources {
        let title = if s.title.trim().is_empty() || s.title.starts_with("chunk ") {
            s.url.clone()
        } else {
            s.title.clone()
        };
        out.push_str(&format!("{}. [{}]({})\n", s.number, title, s.url));
    }
    out
}

/// Citation numbers in `text` that don't match a source (1..=count).
fn unknown_citations(text: &str, count: usize) -> Vec<usize> {
    let mut bad = Vec::new();
    let bytes = text.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'['
            && let Some(len) = text[i + 1..].find(']')
            && let Ok(n) = text[i + 1..i + 1 + len].parse::<usize>()
        {
            if (n == 0 || n > count) && !bad.contains(&n) {
                bad.push(n);
            }
            i += len + 2;
            continue;
        }
        i += 1;
    }
    bad
}

/// Ranks chunks by how many of the sub-question's words they contain (rough, but cheap)
/// and keeps the best `keep`, at most 3 from one page so no single site dominates.
fn pick_relevant(
    question: &str,
    candidates: Vec<(CitationChunk, SourceKind)>,
    keep: usize,
) -> Vec<(CitationChunk, SourceKind)> {
    let terms: HashSet<String> = question
        .to_lowercase()
        .split(|c: char| !c.is_alphanumeric())
        .filter(|w| w.chars().count() > 2)
        .map(String::from)
        .collect();
    let mut scored: Vec<(usize, usize, (CitationChunk, SourceKind))> = candidates
        .into_iter()
        .enumerate()
        .map(|(order, c)| {
            let text = c.0.excerpt.to_lowercase();
            let score = terms.iter().filter(|t| text.contains(t.as_str())).count();
            (score, order, c)
        })
        .collect();
    // best score first; ties keep page order (earlier chunks are usually the main content)
    scored.sort_by(|a, b| b.0.cmp(&a.0).then(a.1.cmp(&b.1)));
    let mut per_page: HashMap<String, usize> = HashMap::new();
    scored
        .into_iter()
        .filter(|(_, _, (c, _))| {
            let count = per_page.entry(c.source.clone()).or_insert(0);
            *count += 1;
            *count <= 3
        })
        .take(keep)
        .map(|(_, _, c)| c)
        .collect()
}

fn parse_sub_questions(v: &Value, max: usize, max_queries: usize) -> Vec<SubQuestion> {
    let list = v
        .get("sub_questions")
        .and_then(Value::as_array)
        .or_else(|| v.as_array());
    list.map(|items| {
        items
            .iter()
            .filter_map(|item| {
                let question = item
                    .get("question")
                    .and_then(Value::as_str)
                    .or_else(|| item.as_str())?
                    .trim()
                    .to_string();
                if question.is_empty() {
                    return None;
                }
                let mut queries: Vec<String> = item
                    .get("queries")
                    .and_then(Value::as_array)
                    .map(|qs| {
                        qs.iter()
                            .filter_map(Value::as_str)
                            .map(str::trim)
                            .filter(|q| !q.is_empty())
                            .map(String::from)
                            .take(max_queries.max(1))
                            .collect()
                    })
                    .unwrap_or_default();
                if queries.is_empty() {
                    queries.push(question.clone());
                }
                Some((question, queries))
            })
            .take(max)
            .enumerate()
            .map(|(i, (question, queries))| SubQuestion {
                id: i + 1,
                question,
                queries,
            })
            .collect()
    })
    .unwrap_or_default()
}

fn as_index(v: &Value) -> Option<usize> {
    v.as_u64().map(|n| n as usize).or_else(|| {
        v.as_str()
            .and_then(|s| s.trim().trim_matches(['[', ']']).parse().ok())
    })
}

/// The first JSON object or array in a model reply (fenced code blocks and prose around
/// it are fine).
fn extract_json(text: &str) -> Option<Value> {
    let trimmed = text.trim();
    if let Ok(v) = serde_json::from_str::<Value>(trimmed) {
        return Some(v);
    }
    for (open, close) in [('{', '}'), ('[', ']')] {
        let start = trimmed.find(open)?;
        let end = trimmed.rfind(close)?;
        if end > start
            && let Ok(v) = serde_json::from_str::<Value>(&trimmed[start..=end])
        {
            return Some(v);
        }
    }
    None
}

/// A report as a knowledge note: YAML front matter (title, question, date, sources) and
/// the Markdown body, ready to save in a profile's knowledge folder.
pub fn report_to_knowledge_note(report: &ResearchReport, date: &str) -> String {
    let esc = |s: &str| s.replace('\\', "\\\\").replace('"', "\\\"");
    let mut out = String::from("---\n");
    out.push_str(&format!("title: \"{}\"\n", esc(&report.question)));
    out.push_str("type: research\n");
    out.push_str(&format!("date: {date}\n"));
    out.push_str(&format!("question: \"{}\"\n", esc(&report.question)));
    out.push_str("sources:\n");
    for s in &report.sources {
        out.push_str(&format!("  - \"{}\"\n", esc(&s.url)));
    }
    out.push_str("---\n\n");
    out.push_str(report.markdown.trim());
    out.push('\n');
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::llm::LlmResponse;
    use std::sync::Arc;

    /// Answers by the kind of request (planner / extraction / critic / writer).
    struct ScriptedLlm {
        critic_gaps_first_round: bool,
        critic_calls: Mutex<usize>,
        prompts: Mutex<Vec<String>>,
    }

    #[async_trait]
    impl LlmProvider for ScriptedLlm {
        async fn chat(&self, system: &str, messages: &[Message]) -> Result<LlmResponse> {
            let prompt = messages[0].content.clone();
            self.prompts.lock().unwrap().push(prompt.clone());
            let text = if system.contains("plan web research") {
                "Sure:\n```json\n{\"sub_questions\":[{\"question\":\"What is WASI?\",\"queries\":[\"wasi overview\"]},{\"question\":\"Who uses WASI?\",\"queries\":[\"wasi adoption\"]}]}\n```".to_string()
            } else if system.contains("extract evidence") {
                if prompt.contains("adoption") || prompt.contains("Who uses") {
                    r#"[{"claim":"Fastly runs WASI in production","source":1}]"#.to_string()
                } else {
                    r#"[{"claim":"WASI is a system interface for WebAssembly","source":"1"},{"claim":"bogus","source":99}]"#.to_string()
                }
            } else if system.contains("gaps") {
                let mut n = self.critic_calls.lock().unwrap();
                *n += 1;
                if self.critic_gaps_first_round && *n == 1 {
                    r#"{"gaps":[{"question":"Is WASI stable?","queries":["wasi stability"]}]}"#
                        .to_string()
                } else {
                    r#"{"gaps":[]}"#.to_string()
                }
            } else {
                "WASI is a system interface for WebAssembly [1], used in production by Fastly [2]. See also [7].".to_string()
            };
            Ok(LlmResponse {
                text,
                usage: Some(Usage {
                    prompt_tokens: 10,
                    output_tokens: 5,
                    cached_tokens: 0,
                }),
            })
        }
    }

    struct FakeSearch {
        fail_on: &'static str,
    }

    #[async_trait]
    impl SearchProvider for FakeSearch {
        fn id(&self) -> &'static str {
            "fake"
        }
        async fn search(&self, query: &str, _max: usize) -> Result<Vec<SearchHit>> {
            if query == self.fail_on {
                anyhow::bail!("rate limited");
            }
            let slug = query.replace(' ', "-");
            Ok(vec![SearchHit {
                title: format!("About {query}"),
                url: format!("https://example.com/{slug}"),
                snippet: format!("snippet for {query}"),
            }])
        }
    }

    struct FakePages;

    #[async_trait]
    impl PageSource for FakePages {
        async fn fetch(&self, url: &str, _max: usize) -> Result<Vec<CitationChunk>> {
            if url.contains("adoption") {
                anyhow::bail!("403");
            }
            Ok(vec![CitationChunk {
                id: 1,
                source: url.to_string(),
                location: "chunk 1".to_string(),
                excerpt: format!("Page text about WASI from {url}"),
            }])
        }
    }

    fn collector() -> (
        Arc<Mutex<Vec<ResearchEvent>>>,
        impl Fn(ResearchEvent) + Send + Sync,
    ) {
        let events = Arc::new(Mutex::new(Vec::new()));
        let sink = events.clone();
        (events, move |e| sink.lock().unwrap().push(e))
    }

    #[tokio::test]
    async fn full_pipeline_with_a_critic_round() {
        let llm = ScriptedLlm {
            critic_gaps_first_round: true,
            critic_calls: Mutex::new(0),
            prompts: Mutex::new(Vec::new()),
        };
        let search = FakeSearch { fail_on: "" };
        let research = DeepResearch::new(&llm, &search, &FakePages, PipelineConfig::default());
        let (events, progress) = collector();

        let report = research.run("  What is WASI?  ", &progress).await.unwrap();

        assert_eq!(report.question, "What is WASI?");
        // planner's 2 + the critic's follow-up
        assert_eq!(report.sub_questions.len(), 3);
        assert_eq!(report.sub_questions[2].question, "Is WASI stable?");
        assert_eq!(report.sub_questions[2].id, 3);
        assert_eq!(report.critic_rounds, 2);
        assert!(report.open_gaps.is_empty());

        // the bogus "source 99" claim is dropped; the snippet stands in for the 403 page
        assert!(report.evidence_count >= 2);
        assert!(
            report
                .sources
                .iter()
                .any(|s| s.excerpt == "snippet for wasi adoption")
        );
        assert!(report.markdown.contains("## Sources\n1. "));
        assert!(
            report.warnings.iter().any(|w| w.contains("[7]")),
            "unknown citation flagged: {:?}",
            report.warnings
        );
        assert!(research.usage().unwrap().prompt_tokens >= 40);

        let events = events.lock().unwrap();
        assert!(matches!(events[0], ResearchEvent::Planned { .. }));
        assert!(
            events
                .iter()
                .any(|e| matches!(e, ResearchEvent::Reading { .. }))
        );
        assert!(
            events
                .iter()
                .any(|e| matches!(e, ResearchEvent::Critic { round: 1, gaps } if gaps.len() == 1))
        );
        assert!(events.iter().any(
            |e| matches!(e, ResearchEvent::FollowUp { sub_questions } if sub_questions[0].id == 3)
        ));
        let writing = events
            .iter()
            .position(|e| *e == ResearchEvent::Writing)
            .expect("writing announced");
        // after writing, only the citation check's warnings can follow
        assert!(
            events[writing + 1..]
                .iter()
                .all(|e| matches!(e, ResearchEvent::Warning { .. }))
        );
    }

    #[tokio::test]
    async fn local_attached_chunks_become_cited_sources_without_web_results() {
        let llm = ScriptedLlm {
            critic_gaps_first_round: false,
            critic_calls: Mutex::new(0),
            prompts: Mutex::new(Vec::new()),
        };
        struct EmptySearch;
        #[async_trait]
        impl SearchProvider for EmptySearch {
            fn id(&self) -> &'static str {
                "empty"
            }
            async fn search(&self, _q: &str, _m: usize) -> Result<Vec<SearchHit>> {
                Ok(Vec::new())
            }
        }
        let local = CitationChunk {
            id: 1,
            source: "notes.md".into(),
            location: "L1-L1".into(),
            excerpt: "WASI is a system interface for WebAssembly.".into(),
        };
        let research = DeepResearch::new(&llm, &EmptySearch, &FakePages, PipelineConfig::default())
            .with_local_sources(vec![local]);
        let (_events, progress) = collector();
        let report = research.run("What is WASI?", &progress).await.unwrap();
        assert!(
            report.evidence_count >= 1,
            "local claim should be extracted"
        );
        assert!(
            report.sources.iter().any(|s| s.url == "notes.md"),
            "local attachment should appear in sources: {:?}",
            report.sources
        );
    }

    #[tokio::test]
    async fn search_failures_become_warnings_and_no_sources_means_no_writer_call() {
        let llm = ScriptedLlm {
            critic_gaps_first_round: false,
            critic_calls: Mutex::new(0),
            prompts: Mutex::new(Vec::new()),
        };
        // every query fails
        struct DownSearch;
        #[async_trait]
        impl SearchProvider for DownSearch {
            fn id(&self) -> &'static str {
                "down"
            }
            async fn search(&self, _q: &str, _m: usize) -> Result<Vec<SearchHit>> {
                anyhow::bail!("service unavailable")
            }
        }
        let research = DeepResearch::new(&llm, &DownSearch, &FakePages, PipelineConfig::default());
        let (_events, progress) = collector();
        let report = research.run("What is WASI?", &progress).await.unwrap();
        assert!(report.sources.is_empty());
        assert!(
            report
                .warnings
                .iter()
                .any(|w| w.contains("service unavailable"))
        );
        assert!(report.markdown.contains("couldn't find sources"));
        let prompts = llm.prompts.lock().unwrap();
        assert!(
            !prompts
                .iter()
                .any(|p| p.contains("Write a clear research report"))
        );
    }

    #[test]
    fn helpers() {
        assert_eq!(
            unknown_citations("a [1] b [2][3] c [9] [x] [0]", 3),
            vec![9, 0]
        );
        assert!(extract_json("noise {\"a\":1} tail").is_some());
        assert!(extract_json("[1,2]").unwrap().is_array());
        assert!(extract_json("nothing here").is_none());

        let picked = pick_relevant(
            "rust async runtime",
            (0..6)
                .map(|i| {
                    (
                        CitationChunk {
                            id: i,
                            source: "https://one.example".into(),
                            location: format!("chunk {i}"),
                            excerpt: if i == 5 {
                                "rust async runtime".into()
                            } else {
                                "other".into()
                            },
                        },
                        SourceKind::WebPage,
                    )
                })
                .collect(),
            10,
        );
        assert_eq!(picked.len(), 3, "at most 3 chunks per page");
        assert_eq!(picked[0].0.id, 5, "most relevant first");

        let report = ResearchReport {
            question: "Is \"x\" good?".into(),
            markdown: "Body [1]".into(),
            sub_questions: Vec::new(),
            sources: vec![ReportSource {
                number: 1,
                url: "https://a.example".into(),
                title: "A".into(),
                excerpt: String::new(),
            }],
            evidence_count: 1,
            critic_rounds: 1,
            open_gaps: Vec::new(),
            warnings: Vec::new(),
        };
        let note = report_to_knowledge_note(&report, "2026-12-13");
        assert!(
            note.starts_with(
                "---\ntitle: \"Is \\\"x\\\" good?\"\ntype: research\ndate: 2026-12-13\n"
            )
        );
        assert!(note.contains("  - \"https://a.example\"\n---\n\nBody [1]\n"));
    }
}
