use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::time::Duration;

use anyhow::{Context, Result, bail};
use reqwest::Client;
use rusqlite::{Connection, params};
use serde::{Deserialize, Serialize};

const DEFAULT_OLLAMA_HOST: &str = "http://localhost:11434";
const DEFAULT_EMBED_MODEL: &str = "bge-m3";
const OLLAMA_EMBED_TIMEOUT_SECS: u64 = 3;
const RRF_DEFAULT_K: f64 = 60.0;

mod chunk;
pub mod frontmatter;
mod sync;
pub mod wiki_index;
pub use chunk::chunk_text;
pub use frontmatter::{DocFrontmatter, extract_wikilinks, parse_frontmatter, render_frontmatter};
pub use sync::{DocStatus, EmbeddingHealth, SyncReport, embedding_health, read_document};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WikiNodeDto {
    pub path: String,
    pub kind: String,
    pub title: String,
    pub summary: String,
    pub scope: String,
    pub projects: Vec<String>,
    pub tags: Vec<String>,
    pub sources: Vec<String>,
    pub compiled_at: Option<i64>,
    pub updated_at: i64,
    pub backlink_count: usize,
    pub outlink_count: usize,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WikiBacklinkDto {
    pub src_path: String,
    pub src_title: String,
    pub src_kind: String,
    pub edge_type: String,
}

fn default_source_mode() -> String {
    "bm25".to_string()
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RagHit {
    pub path: String,
    pub title: String,
    pub snippet: String,
    pub score: f64,
    #[serde(default = "default_source_mode")]
    pub source_mode: String,
}

pub fn default_embed_model() -> String {
    std::env::var("OMEGAZ_EMBED_MODEL")
        .ok()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| DEFAULT_EMBED_MODEL.to_string())
}

pub(crate) fn resolve_ollama_host(ollama_host: Option<&str>) -> String {
    ollama_host
        .map(str::trim)
        .filter(|h| !h.is_empty())
        .map(ToOwned::to_owned)
        .or_else(|| {
            std::env::var("OLLAMA_HOST")
                .ok()
                .map(|h| h.trim().to_string())
                .filter(|h| !h.is_empty())
        })
        .unwrap_or_else(|| DEFAULT_OLLAMA_HOST.to_string())
        .trim_end_matches('/')
        .to_string()
}

#[derive(Deserialize)]
struct OllamaEmbedResponse {
    embeddings: Option<Vec<Vec<f32>>>,
    embedding: Option<Vec<f32>>,
}

#[derive(Deserialize)]
struct OllamaLegacyEmbeddingsResponse {
    embedding: Vec<f32>,
}

pub async fn fetch_ollama_embedding(host: &str, model: &str, text: &str) -> Result<Vec<f32>> {
    fetch_ollama_embedding_with_timeout(host, model, text, OLLAMA_EMBED_TIMEOUT_SECS).await
}

/// Same as [`fetch_ollama_embedding`] with a custom timeout. Indexing uses a longer one:
/// the first call may have to load the embedding model into memory.
pub(crate) async fn fetch_ollama_embedding_with_timeout(
    host: &str,
    model: &str,
    text: &str,
    timeout_secs: u64,
) -> Result<Vec<f32>> {
    let base = host.trim().trim_end_matches('/');
    if base.is_empty() {
        bail!("Ollama host cannot be empty");
    }

    let client = Client::builder()
        .timeout(Duration::from_secs(timeout_secs))
        .build()
        .context("failed to build reqwest client for Ollama embeddings")?;

    let embed_url = format!("{base}/api/embed");
    let primary_resp = client
        .post(&embed_url)
        .json(&serde_json::json!({
            "model": model,
            "input": text,
        }))
        .send()
        .await;

    if let Ok(resp) = primary_resp
        && resp.status().is_success()
        && let Ok(parsed) = resp.json::<OllamaEmbedResponse>().await
    {
        if let Some(first) = parsed.embeddings.and_then(|mut v| {
            if v.is_empty() {
                None
            } else {
                Some(v.swap_remove(0))
            }
        }) && !first.is_empty()
        {
            return Ok(first);
        }
        if let Some(vec) = parsed.embedding
            && !vec.is_empty()
        {
            return Ok(vec);
        }
    }

    // Fallback to legacy `/api/embeddings` endpoint.
    let legacy_url = format!("{base}/api/embeddings");
    let legacy_resp = client
        .post(&legacy_url)
        .json(&serde_json::json!({
            "model": model,
            "prompt": text,
        }))
        .send()
        .await
        .with_context(|| format!("failed to reach Ollama embedding endpoint at {base}"))?;

    if !legacy_resp.status().is_success() {
        bail!(
            "Ollama embedding request failed with status {}",
            legacy_resp.status()
        );
    }

    let parsed: OllamaLegacyEmbeddingsResponse = legacy_resp
        .json()
        .await
        .context("failed to parse Ollama /api/embeddings response")?;
    if parsed.embedding.is_empty() {
        bail!("Ollama returned an empty embedding vector");
    }
    Ok(parsed.embedding)
}

pub fn cosine_similarity(a: &[f32], b: &[f32]) -> f64 {
    if a.is_empty() || a.len() != b.len() {
        return 0.0;
    }

    let mut dot = 0.0_f64;
    let mut norm_a = 0.0_f64;
    let mut norm_b = 0.0_f64;

    for (&x, &y) in a.iter().zip(b.iter()) {
        let xf = f64::from(x);
        let yf = f64::from(y);
        dot += xf * yf;
        norm_a += xf * xf;
        norm_b += yf * yf;
    }

    if norm_a == 0.0 || norm_b == 0.0 {
        return 0.0;
    }

    dot / (norm_a.sqrt() * norm_b.sqrt())
}

pub fn rrf_fuse(bm25_ids: &[String], vec_ids: &[String], k: f64) -> Vec<(String, f64)> {
    let mut scores: HashMap<String, f64> = HashMap::new();

    let mut seen_bm25 = HashSet::new();
    for (rank, id) in bm25_ids.iter().enumerate() {
        if seen_bm25.insert(id.as_str()) {
            *scores.entry(id.clone()).or_insert(0.0) += 1.0 / (k + (rank as f64) + 1.0);
        }
    }

    let mut seen_vec = HashSet::new();
    for (rank, id) in vec_ids.iter().enumerate() {
        if seen_vec.insert(id.as_str()) {
            *scores.entry(id.clone()).or_insert(0.0) += 1.0 / (k + (rank as f64) + 1.0);
        }
    }

    let mut fused: Vec<(String, f64)> = scores.into_iter().collect();
    fused.sort_by(|a, b| b.1.total_cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
    fused
}

pub struct KnowledgeStore {
    conn: Connection,
}

impl KnowledgeStore {
    pub fn open(db_path: &Path) -> Result<Self> {
        if let Some(parent) = db_path.parent()
            && !parent.as_os_str().is_empty()
        {
            fs::create_dir_all(parent)
                .with_context(|| format!("failed to create directory {}", parent.display()))?;
        }

        let conn = Connection::open(db_path)
            .with_context(|| format!("failed to open knowledge db at {}", db_path.display()))?;

        conn.execute_batch(
            "CREATE VIRTUAL TABLE IF NOT EXISTS docs_fts USING fts5(path UNINDEXED, title, body);
             CREATE TABLE IF NOT EXISTS doc_embeddings (
                 path TEXT PRIMARY KEY,
                 title TEXT NOT NULL,
                 snippet TEXT NOT NULL,
                 model TEXT NOT NULL,
                 vector_json TEXT NOT NULL
             );
             CREATE TABLE IF NOT EXISTS wiki_nodes (
                 path TEXT PRIMARY KEY,
                 kind TEXT NOT NULL,
                 title TEXT NOT NULL,
                 summary TEXT NOT NULL DEFAULT '',
                 scope TEXT NOT NULL DEFAULT 'shared',
                 projects_json TEXT NOT NULL DEFAULT '[]',
                 tags_json TEXT NOT NULL DEFAULT '[]',
                 sources_json TEXT NOT NULL DEFAULT '[]',
                 compiled_at INTEGER,
                 updated_at INTEGER NOT NULL
             );
             CREATE TABLE IF NOT EXISTS wiki_edges (
                 src_path TEXT NOT NULL,
                 dst_path TEXT NOT NULL,
                 edge_type TEXT NOT NULL,
                 weight REAL NOT NULL DEFAULT 1.0,
                 PRIMARY KEY (src_path, dst_path, edge_type)
             );
             CREATE INDEX IF NOT EXISTS idx_wiki_edges_dst ON wiki_edges(dst_path);
             CREATE INDEX IF NOT EXISTS idx_wiki_nodes_kind ON wiki_nodes(kind);",
        )
        .context("failed to initialize knowledge tables")?;

        Ok(Self { conn })
    }

    pub fn index_directory(&mut self, dir: &Path) -> Result<usize> {
        if !dir.exists() {
            return Ok(0);
        }

        let mut files = Vec::new();
        collect_indexable_files(dir, &mut files)?;
        files.sort();

        let tx = self
            .conn
            .transaction()
            .context("failed to start transaction for indexing")?;

        let mut indexed = 0usize;
        let mut wiki_updates: Vec<(String, String, i64)> = Vec::new();
        for file_path in files {
            let Some(body) = read_document(&file_path) else {
                continue;
            };
            let title = extract_title(&file_path, &body);
            let path_str = file_path.to_string_lossy().into_owned();
            let rel_path = relative_path(dir, &file_path);
            let updated_at = file_mtime_secs(&file_path);

            tx.execute("DELETE FROM docs_fts WHERE path = ?1", params![&path_str])
                .with_context(|| format!("failed to delete previous index for {path_str}"))?;
            tx.execute(
                "INSERT INTO docs_fts (path, title, body) VALUES (?1, ?2, ?3)",
                params![&path_str, &title, &body],
            )
            .with_context(|| format!("failed to insert document {path_str}"))?;

            wiki_updates.push((rel_path, body, updated_at));
            indexed += 1;
        }

        tx.commit().context("failed to commit knowledge index")?;

        for (rel_path, body, updated_at) in wiki_updates {
            self.upsert_wiki_node_and_edges(&rel_path, &body, updated_at)?;
        }

        Ok(indexed)
    }

    pub fn search(&self, query: &str, limit: usize) -> Result<Vec<RagHit>> {
        if limit == 0 {
            return Ok(Vec::new());
        }

        let Some(fts_query) = sanitize_fts5_query(query) else {
            return Ok(Vec::new());
        };

        let mut stmt = self
            .conn
            .prepare(
                "SELECT path, title, snippet(docs_fts, 2, '[', ']', '...', 24), bm25(docs_fts) \
                 FROM docs_fts \
                 WHERE docs_fts MATCH ?1 \
                 ORDER BY bm25(docs_fts) \
                 LIMIT ?2",
            )
            .context("failed to prepare FTS5 search query")?;

        let limit_i64 = i64::try_from(limit).unwrap_or(i64::MAX);
        let rows = stmt
            .query_map(params![fts_query, limit_i64], |row| {
                Ok(RagHit {
                    path: row.get(0)?,
                    title: row.get(1)?,
                    snippet: row.get(2)?,
                    score: row.get(3)?,
                    source_mode: "bm25".to_string(),
                })
            })
            .context("failed to execute FTS5 search query")?;

        let mut hits = Vec::new();
        for row in rows {
            hits.push(row.context("failed to decode RagHit row")?);
        }
        Ok(hits)
    }

    /// Index `dir` for keyword and vector search. Incremental: only new or changed files
    /// are re-indexed / re-embedded, and deleted files are dropped from the index.
    /// Returns (documents in the index, documents with an embedding).
    pub async fn index_directory_hybrid(
        &mut self,
        dir: &Path,
        ollama_host: Option<&str>,
        embed_model: &str,
    ) -> Result<(usize, usize)> {
        let report = self.sync_directory(dir, ollama_host, embed_model).await?;
        Ok((report.total, report.embedded_total))
    }

    pub async fn search_hybrid(
        &self,
        query: &str,
        limit: usize,
        ollama_host: Option<&str>,
        embed_model: &str,
    ) -> Result<Vec<RagHit>> {
        if limit == 0 {
            return Ok(Vec::new());
        }

        let candidate_limit = limit.saturating_mul(3);
        let bm25_hits = self.search(query, candidate_limit)?;

        let model = if embed_model.trim().is_empty() {
            default_embed_model()
        } else {
            embed_model.trim().to_string()
        };

        // chunk vectors (current) or whole-document vectors (indexes from older versions)
        let use_chunks = self.has_chunks(&model)?;
        let stored_rows = if use_chunks {
            Vec::new()
        } else {
            self.load_embeddings_for_model(&model)?
        };
        if !use_chunks && stored_rows.is_empty() {
            return Ok(bm25_hits.into_iter().take(limit).collect());
        }

        let host = resolve_ollama_host(ollama_host);
        let query_vec = match fetch_ollama_embedding(&host, &model, query).await {
            Ok(v) => v,
            Err(_) => {
                // Fall back cleanly to BM25 if Ollama is offline.
                return Ok(bm25_hits.into_iter().take(limit).collect());
            }
        };

        let mut scored_vec: Vec<(StoredEmbedding, f64)> = if use_chunks {
            self.best_chunks(&model, &query_vec)?
        } else {
            stored_rows
                .into_iter()
                .filter_map(|row| {
                    let sim = cosine_similarity(&query_vec, &row.vector);
                    if sim.is_finite() && sim > 0.0 {
                        Some((row, sim))
                    } else {
                        None
                    }
                })
                .collect()
        };

        scored_vec.sort_by(|a, b| b.1.total_cmp(&a.1).then_with(|| a.0.path.cmp(&b.0.path)));
        scored_vec.truncate(candidate_limit);

        let bm25_ids: Vec<String> = bm25_hits.iter().map(|h| h.path.clone()).collect();
        let vec_ids: Vec<String> = scored_vec.iter().map(|(r, _)| r.path.clone()).collect();

        let bm25_map: HashMap<String, RagHit> =
            bm25_hits.into_iter().map(|h| (h.path.clone(), h)).collect();
        let vec_map: HashMap<String, StoredEmbedding> = scored_vec
            .into_iter()
            .map(|(r, _)| (r.path.clone(), r))
            .collect();

        let fused = rrf_fuse(&bm25_ids, &vec_ids, RRF_DEFAULT_K);
        let mut results = Vec::with_capacity(limit.min(fused.len()));

        for (path, score) in fused.into_iter().take(limit) {
            let hit = match (bm25_map.get(&path), vec_map.get(&path)) {
                (Some(bm25), Some(vec_row)) => RagHit {
                    path,
                    title: bm25.title.clone(),
                    // the best-matching chunk is a fuller, more relevant passage than the
                    // short keyword snippet
                    snippet: if use_chunks || bm25.snippet.trim().is_empty() {
                        vec_row.snippet.clone()
                    } else {
                        bm25.snippet.clone()
                    },
                    score,
                    source_mode: "hybrid".to_string(),
                },
                (None, Some(vec_row)) => RagHit {
                    path,
                    title: vec_row.title.clone(),
                    snippet: vec_row.snippet.clone(),
                    score,
                    source_mode: "vector".to_string(),
                },
                (Some(bm25), None) => RagHit {
                    path,
                    title: bm25.title.clone(),
                    snippet: bm25.snippet.clone(),
                    score,
                    source_mode: "bm25".to_string(),
                },
                (None, None) => continue,
            };
            results.push(hit);
        }

        Ok(results)
    }

    fn load_embeddings_for_model(&self, model: &str) -> Result<Vec<StoredEmbedding>> {
        let mut stmt = self
            .conn
            .prepare(
                "SELECT path, title, snippet, vector_json \
                 FROM doc_embeddings \
                 WHERE model = ?1",
            )
            .context("failed to prepare doc_embeddings query")?;

        let rows = stmt
            .query_map(params![model], |row| {
                let path: String = row.get(0)?;
                let title: String = row.get(1)?;
                let snippet: String = row.get(2)?;
                let vector_json: String = row.get(3)?;
                Ok((path, title, snippet, vector_json))
            })
            .context("failed to execute doc_embeddings query")?;

        let mut out = Vec::new();
        for row in rows {
            let (path, title, snippet, vector_json) =
                row.context("failed to decode doc_embeddings row")?;
            if let Ok(vector) = serde_json::from_str::<Vec<f32>>(&vector_json)
                && !vector.is_empty()
            {
                out.push(StoredEmbedding {
                    path,
                    title,
                    snippet,
                    vector,
                });
            }
        }
        Ok(out)
    }

    pub fn upsert_wiki_node_and_edges(
        &self,
        rel_path: &str,
        raw_text: &str,
        updated_at: i64,
    ) -> Result<()> {
        let rel_path = rel_path.replace('\\', "/");
        let (fm, body) = parse_frontmatter(raw_text);
        let title = extract_title(Path::new(&rel_path), raw_text);

        let default_kind = if rel_path == "index.md" {
            "index"
        } else if rel_path.starts_with("sources/")
            || matches!(
                Path::new(&rel_path)
                    .extension()
                    .and_then(|e| e.to_str())
                    .map(str::to_ascii_lowercase)
                    .as_deref(),
                Some("pdf" | "txt")
            )
        {
            "source"
        } else {
            "wiki"
        };
        let kind = fm
            .kind
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or(default_kind)
            .to_string();

        let projects = dedup_clean(fm.projects);
        let tags = dedup_clean(fm.tags);
        let sources = dedup_clean(fm.sources);

        let scope = fm
            .scope
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(ToOwned::to_owned)
            .unwrap_or_else(|| {
                if projects.len() == 1 {
                    format!("project:{}", projects[0])
                } else {
                    "shared".to_string()
                }
            });

        let summary = extract_summary(body, 200);
        let projects_json = serde_json::to_string(&projects)?;
        let tags_json = serde_json::to_string(&tags)?;
        let sources_json = serde_json::to_string(&sources)?;

        self.conn
            .execute(
                "INSERT INTO wiki_nodes (
                     path, kind, title, summary, scope,
                     projects_json, tags_json, sources_json, compiled_at, updated_at
                 ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, NULL, ?9)
                 ON CONFLICT(path) DO UPDATE SET
                     kind = excluded.kind,
                     title = excluded.title,
                     summary = excluded.summary,
                     scope = excluded.scope,
                     projects_json = excluded.projects_json,
                     tags_json = excluded.tags_json,
                     sources_json = excluded.sources_json,
                     updated_at = excluded.updated_at",
                params![
                    &rel_path,
                    &kind,
                    &title,
                    &summary,
                    &scope,
                    &projects_json,
                    &tags_json,
                    &sources_json,
                    updated_at
                ],
            )
            .with_context(|| format!("failed to upsert wiki node for {rel_path}"))?;

        let existing_nodes = self.load_wiki_node_index()?;

        self.conn
            .execute(
                "DELETE FROM wiki_edges WHERE src_path = ?1",
                params![&rel_path],
            )
            .with_context(|| format!("failed to clear wiki edges for {rel_path}"))?;

        let mut insert_edge = self
            .conn
            .prepare(
                "INSERT OR IGNORE INTO wiki_edges (src_path, dst_path, edge_type, weight) \
                 VALUES (?1, ?2, ?3, ?4)",
            )
            .context("failed to prepare wiki_edges insert")?;

        for target in extract_wikilinks(body) {
            let resolved = resolve_wikilink_target(&target, &existing_nodes);
            insert_edge.execute(params![&rel_path, &resolved, "wikilink", 1.0_f64])?;
        }
        for source in &sources {
            insert_edge.execute(params![&rel_path, source, "source_of", 1.0_f64])?;
        }
        for project in &projects {
            let dst = format!("project:{project}");
            insert_edge.execute(params![&rel_path, &dst, "project", 1.0_f64])?;
        }
        for tag in &tags {
            let dst = format!("tag:{tag}");
            insert_edge.execute(params![&rel_path, &dst, "tag", 1.0_f64])?;
        }

        Ok(())
    }

    pub fn delete_wiki_node(&self, rel_path: &str) -> Result<()> {
        let rel_path = rel_path.replace('\\', "/");
        self.conn
            .execute("DELETE FROM wiki_nodes WHERE path = ?1", params![&rel_path])
            .with_context(|| format!("failed to delete wiki node {rel_path}"))?;
        self.conn
            .execute(
                "DELETE FROM wiki_edges WHERE src_path = ?1",
                params![&rel_path],
            )
            .with_context(|| format!("failed to delete wiki edges for {rel_path}"))?;
        Ok(())
    }

    pub fn remove_document(&self, abs_path: &str, rel_path: &str) -> Result<()> {
        self.conn
            .execute("DELETE FROM docs_fts WHERE path = ?1", params![abs_path])?;
        self.conn.execute(
            "DELETE FROM doc_embeddings WHERE path = ?1",
            params![abs_path],
        )?;
        let _ = self
            .conn
            .execute("DELETE FROM doc_chunks WHERE path = ?1", params![abs_path]);
        let _ = self
            .conn
            .execute("DELETE FROM doc_meta WHERE path = ?1", params![abs_path]);
        self.delete_wiki_node(rel_path)?;
        Ok(())
    }

    pub fn list_wiki_nodes(&self, project_filter: Option<&str>) -> Result<Vec<WikiNodeDto>> {
        let filter = project_filter.map(str::trim).filter(|s| !s.is_empty());

        let mut stmt = self
            .conn
            .prepare(
                "SELECT path, kind, title, summary, scope, projects_json, tags_json, \
                        sources_json, compiled_at, updated_at \
                 FROM wiki_nodes",
            )
            .context("failed to prepare list_wiki_nodes query")?;

        let rows = stmt
            .query_map([], |row| {
                let path: String = row.get(0)?;
                let kind: String = row.get(1)?;
                let title: String = row.get(2)?;
                let summary: String = row.get(3)?;
                let scope: String = row.get(4)?;
                let projects_json: String = row.get(5)?;
                let tags_json: String = row.get(6)?;
                let sources_json: String = row.get(7)?;
                let compiled_at: Option<i64> = row.get(8)?;
                let updated_at: i64 = row.get(9)?;
                Ok((
                    path,
                    kind,
                    title,
                    summary,
                    scope,
                    projects_json,
                    tags_json,
                    sources_json,
                    compiled_at,
                    updated_at,
                ))
            })
            .context("failed to execute list_wiki_nodes query")?;

        let mut outlink_counts: HashMap<String, usize> = HashMap::new();
        {
            let mut edge_stmt = self.conn.prepare(
                "SELECT src_path, COUNT(*) \
                 FROM wiki_edges \
                 WHERE edge_type IN ('wikilink', 'source_of') \
                 GROUP BY src_path",
            )?;
            let edge_rows = edge_stmt.query_map([], |r| {
                Ok((r.get::<_, String>(0)?, r.get::<_, i64>(1)? as usize))
            })?;
            for r in edge_rows.flatten() {
                outlink_counts.insert(r.0, r.1);
            }
        }

        let mut nodes = Vec::new();
        for row in rows {
            let (
                path,
                kind,
                title,
                summary,
                scope,
                projects_json,
                tags_json,
                sources_json,
                compiled_at,
                updated_at,
            ) = row.context("failed to decode wiki_nodes row")?;

            let projects: Vec<String> = serde_json::from_str(&projects_json).unwrap_or_default();
            let tags: Vec<String> = serde_json::from_str(&tags_json).unwrap_or_default();
            let sources: Vec<String> = serde_json::from_str(&sources_json).unwrap_or_default();

            if let Some(proj) = filter {
                let expected_scope = format!("project:{proj}");
                let matches = scope == "shared"
                    || scope == expected_scope
                    || projects.iter().any(|p| p == proj);
                if !matches {
                    continue;
                }
            }

            let backlink_count = self.get_wiki_backlinks(&path)?.len();
            let outlink_count = outlink_counts.get(&path).copied().unwrap_or(0);

            nodes.push(WikiNodeDto {
                path,
                kind,
                title,
                summary,
                scope,
                projects,
                tags,
                sources,
                compiled_at,
                updated_at,
                backlink_count,
                outlink_count,
            });
        }

        nodes.sort_by(|a, b| {
            let a_is_index = a.kind == "index";
            let b_is_index = b.kind == "index";
            b_is_index
                .cmp(&a_is_index)
                .then_with(|| b.updated_at.cmp(&a.updated_at))
                .then_with(|| a.path.cmp(&b.path))
        });

        Ok(nodes)
    }

    pub fn get_wiki_backlinks(&self, path: &str) -> Result<Vec<WikiBacklinkDto>> {
        let norm_path = path.replace('\\', "/");
        let node_title: Option<String> = self
            .conn
            .query_row(
                "SELECT title FROM wiki_nodes WHERE path = ?1",
                params![&norm_path],
                |r| r.get(0),
            )
            .ok();

        let mut candidates: HashSet<String> = HashSet::new();
        candidates.insert(norm_path.clone());

        if let Some(stem) = Path::new(&norm_path).file_stem().and_then(|s| s.to_str()) {
            let slug = wiki_slug(stem);
            if !slug.is_empty() {
                candidates.insert(format!("wikilink:{slug}"));
            }
        }
        let path_slug = wiki_slug(norm_path.strip_suffix(".md").unwrap_or(&norm_path));
        if !path_slug.is_empty() {
            candidates.insert(format!("wikilink:{path_slug}"));
        }
        if let Some(title) = node_title.as_deref() {
            let title_slug = wiki_slug(title);
            if !title_slug.is_empty() {
                candidates.insert(format!("wikilink:{title_slug}"));
            }
        }

        let mut stmt = self
            .conn
            .prepare(
                "SELECT e.src_path, n.title, n.kind, e.edge_type \
                 FROM wiki_edges e \
                 JOIN wiki_nodes n ON e.src_path = n.path \
                 WHERE e.dst_path = ?1 AND e.src_path != ?2",
            )
            .context("failed to prepare get_wiki_backlinks query")?;

        let mut seen: HashSet<(String, String)> = HashSet::new();
        let mut backlinks = Vec::new();
        for dst in candidates {
            let rows = stmt.query_map(params![&dst, &norm_path], |row| {
                Ok(WikiBacklinkDto {
                    src_path: row.get(0)?,
                    src_title: row.get(1)?,
                    src_kind: row.get(2)?,
                    edge_type: row.get(3)?,
                })
            })?;
            for row in rows {
                let item = row.context("failed to decode WikiBacklinkDto row")?;
                if seen.insert((item.src_path.clone(), item.edge_type.clone())) {
                    backlinks.push(item);
                }
            }
        }

        backlinks.sort_by(|a, b| {
            a.src_path
                .cmp(&b.src_path)
                .then_with(|| a.edge_type.cmp(&b.edge_type))
        });

        Ok(backlinks)
    }

    pub fn list_projects(&self) -> Result<Vec<String>> {
        let mut stmt = self
            .conn
            .prepare("SELECT scope, projects_json FROM wiki_nodes")
            .context("failed to prepare list_projects query")?;
        let rows = stmt.query_map([], |row| {
            Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
        })?;

        let mut set: HashSet<String> = HashSet::new();
        for row in rows {
            let (scope, projects_json) = row?;
            if let Some(proj) = scope
                .strip_prefix("project:")
                .map(str::trim)
                .filter(|s| !s.is_empty())
            {
                set.insert(proj.to_string());
            }
            if let Ok(list) = serde_json::from_str::<Vec<String>>(&projects_json) {
                for p in list {
                    let trimmed = p.trim();
                    if !trimmed.is_empty() {
                        set.insert(trimmed.to_string());
                    }
                }
            }
        }

        let mut projects: Vec<String> = set.into_iter().collect();
        projects.sort();
        Ok(projects)
    }

    fn load_wiki_node_index(&self) -> Result<Vec<(String, String)>> {
        let mut stmt = self
            .conn
            .prepare("SELECT path, title FROM wiki_nodes")
            .context("failed to prepare wiki_nodes index query")?;
        let rows = stmt.query_map([], |row| {
            Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
        })?;
        let mut out = Vec::new();
        for row in rows {
            out.push(row?);
        }
        Ok(out)
    }
}

pub(crate) struct StoredEmbedding {
    path: String,
    title: String,
    snippet: String,
    vector: Vec<f32>,
}

pub fn format_rag_context(hits: &[RagHit]) -> String {
    if hits.is_empty() {
        return String::new();
    }

    let mut out = String::from("## Retrieved Knowledge\n");
    for (idx, hit) in hits.iter().enumerate() {
        out.push_str(&format!(
            "\n[{}] {} ({})\n{}\n",
            idx + 1,
            hit.title,
            hit.path,
            hit.snippet.trim()
        ));
    }
    out
}

pub(crate) fn truncate_chars(text: &str, max_chars: usize) -> String {
    let mut iter = text.chars();
    let collected: String = iter.by_ref().take(max_chars).collect();
    if iter.next().is_some() {
        format!("{collected}...")
    } else {
        collected
    }
}

pub(crate) fn collect_indexable_files(dir: &Path, out: &mut Vec<PathBuf>) -> Result<()> {
    let entries =
        fs::read_dir(dir).with_context(|| format!("failed to read directory {}", dir.display()))?;

    for entry in entries {
        let entry = entry?;
        let path = entry.path();
        let file_type = entry.file_type()?;

        if file_type.is_dir() {
            if let Some(name) = path.file_name().and_then(|n| n.to_str())
                && matches!(name, ".git" | "target" | "node_modules")
            {
                continue;
            }
            collect_indexable_files(&path, out)?;
        } else if file_type.is_file() && is_indexable_extension(&path) {
            out.push(path);
        }
    }
    Ok(())
}

pub(crate) fn is_indexable_extension(path: &Path) -> bool {
    path.extension()
        .and_then(|ext| ext.to_str())
        .map(|ext| matches!(ext.to_ascii_lowercase().as_str(), "md" | "txt" | "pdf"))
        .unwrap_or(false)
}

pub(crate) fn relative_path(dir: &Path, file: &Path) -> String {
    file.strip_prefix(dir)
        .unwrap_or(file)
        .to_string_lossy()
        .replace('\\', "/")
}

fn file_mtime_secs(path: &Path) -> i64 {
    fs::metadata(path)
        .ok()
        .and_then(|m| m.modified().ok())
        .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

fn dedup_clean(items: Vec<String>) -> Vec<String> {
    let mut seen = HashSet::new();
    let mut out = Vec::new();
    for item in items {
        let trimmed = item.trim();
        if !trimmed.is_empty() && seen.insert(trimmed.to_string()) {
            out.push(trimmed.to_string());
        }
    }
    out
}

fn wiki_slug(text: &str) -> String {
    let lower = text.trim().to_lowercase();
    let mut out = String::with_capacity(lower.len());
    let mut prev_dash = false;
    for ch in lower.chars() {
        if ch.is_control() {
            continue;
        }
        if ch.is_whitespace() || ch.is_ascii_punctuation() {
            if !prev_dash && !out.is_empty() {
                out.push('-');
                prev_dash = true;
            }
        } else {
            out.push(ch);
            prev_dash = false;
        }
    }
    while out.ends_with('-') {
        out.pop();
    }
    out
}

fn resolve_wikilink_target(target: &str, existing_nodes: &[(String, String)]) -> String {
    let trimmed = target.trim();
    let target_lower = trimmed.to_lowercase();
    let target_with_md = if target_lower.ends_with(".md") {
        target_lower.clone()
    } else {
        format!("{target_lower}.md")
    };

    // 1. Exact path match (case-insensitive)
    for (path, _) in existing_nodes {
        let path_lower = path.to_lowercase();
        if path_lower == target_lower || path_lower == target_with_md {
            return path.clone();
        }
    }

    // 2. File stem match (case-insensitive)
    for (path, _) in existing_nodes {
        if let Some(stem) = Path::new(path).file_stem().and_then(|s| s.to_str())
            && stem.to_lowercase() == target_lower
        {
            return path.clone();
        }
    }

    // 3. Title match (case-insensitive)
    for (path, title) in existing_nodes {
        if title.trim().to_lowercase() == target_lower {
            return path.clone();
        }
    }

    format!("wikilink:{}", wiki_slug(trimmed))
}

fn extract_summary(body: &str, max_chars: usize) -> String {
    let mut in_fence: Option<(char, usize)> = None;
    let mut parts: Vec<String> = Vec::new();
    let mut total_chars = 0usize;

    for raw_line in body.lines() {
        let line = raw_line.trim();
        if let Some((fence_ch, fence_len)) = in_fence {
            let count = line.chars().take_while(|&c| c == fence_ch).count();
            if count >= fence_len && line[count..].trim().is_empty() {
                in_fence = None;
            }
            continue;
        }
        if line.starts_with("```") {
            let count = line.chars().take_while(|&c| c == '`').count();
            in_fence = Some(('`', count));
            continue;
        }
        if line.starts_with("~~~") {
            let count = line.chars().take_while(|&c| c == '~').count();
            in_fence = Some(('~', count));
            continue;
        }

        if line.is_empty()
            || line.starts_with('#')
            || line == "---"
            || line == "***"
            || line == "___"
        {
            continue;
        }

        let cleaned = strip_inline_markup(line);
        if cleaned.is_empty() {
            continue;
        }
        total_chars += cleaned.chars().count() + 1;
        parts.push(cleaned);
        if total_chars >= max_chars + 16 {
            break;
        }
    }

    let joined = parts.join(" ");
    let collapsed = joined.split_whitespace().collect::<Vec<_>>().join(" ");
    truncate_chars(&collapsed, max_chars)
}

fn strip_inline_markup(line: &str) -> String {
    let mut s = line.trim();
    for prefix in ["- ", "* ", "+ ", "> "] {
        if let Some(rest) = s.strip_prefix(prefix) {
            s = rest.trim();
        }
    }
    // Replace [[Target|Display]] -> Display and [[Target]] -> Target
    let mut out = String::with_capacity(s.len());
    let mut rest = s;
    while let Some(start) = rest.find("[[") {
        out.push_str(&rest[..start]);
        let after = &rest[start + 2..];
        if let Some(end) = after.find("]]") {
            let inner = &after[..end];
            let display = inner
                .split_once('|')
                .map(|(_, d)| d)
                .unwrap_or(inner)
                .trim();
            out.push_str(display);
            rest = &after[end + 2..];
        } else {
            out.push_str("[[");
            rest = after;
        }
    }
    out.push_str(rest);
    out
}

pub(crate) fn extract_title(path: &Path, body: &str) -> String {
    let (fm, content) = parse_frontmatter(body);
    if let Some(title) = fm.title.as_deref().map(str::trim).filter(|t| !t.is_empty()) {
        return title.to_string();
    }
    for line in content.lines() {
        let trimmed = line.trim();
        if let Some(rest) = trimmed.strip_prefix('#') {
            let heading = rest.trim_start_matches('#').trim();
            if !heading.is_empty() {
                return heading.to_string();
            }
        }
    }
    path.file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("Untitled")
        .to_string()
}

fn sanitize_fts5_query(query: &str) -> Option<String> {
    let tokens: Vec<String> = query
        .split(|c: char| !c.is_alphanumeric() && c != '_')
        .filter(|t| !t.is_empty())
        .map(|t| format!("\"{}\"", t.replace('"', "")))
        .collect();

    if tokens.is_empty() {
        None
    } else {
        Some(tokens.join(" OR "))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicU64, Ordering};

    static TEST_COUNTER: AtomicU64 = AtomicU64::new(0);

    fn make_temp_dir(label: &str) -> PathBuf {
        let id = TEST_COUNTER.fetch_add(1, Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!(
            "omegaz_rag_test_{}_{}_{}",
            label,
            std::process::id(),
            id
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn index_and_search_markdown_files() {
        let root = make_temp_dir("basic");
        let docs_dir = root.join("docs");
        fs::create_dir_all(&docs_dir).unwrap();

        fs::write(
            docs_dir.join("sql_safety.md"),
            "# SQL Safety Guide\n\nAlways validate queries with sqlparser before running them against production.\n",
        )
        .unwrap();
        fs::write(
            docs_dir.join("architecture.md"),
            "# Harness Architecture\n\nLayer 1 holds the core system prompt while Layer 2 loads RAG snippets on demand.\n",
        )
        .unwrap();
        // Non-indexable file should be ignored
        fs::write(docs_dir.join("ignore.json"), r#"{"sqlparser": true}"#).unwrap();

        let db_path = root.join("db").join("knowledge.sqlite");
        let mut store = KnowledgeStore::open(&db_path).unwrap();

        let count = store.index_directory(&docs_dir).unwrap();
        assert_eq!(count, 2);

        // Re-indexing should not duplicate rows
        let recount = store.index_directory(&docs_dir).unwrap();
        assert_eq!(recount, 2);

        let hits = store.search("sqlparser production", 5).unwrap();
        assert_eq!(hits.len(), 1);
        assert_eq!(hits[0].title, "SQL Safety Guide");
        assert!(hits[0].path.ends_with("sql_safety.md"));
        assert!(hits[0].snippet.contains("[sqlparser]"));

        let ctx = format_rag_context(&hits);
        assert!(ctx.contains("SQL Safety Guide"));
        assert!(ctx.contains("[sqlparser]"));

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn special_characters_in_query_do_not_error() {
        let root = make_temp_dir("special_chars");
        let docs_dir = root.join("docs");
        fs::create_dir_all(&docs_dir).unwrap();

        fs::write(
            docs_dir.join("notes.txt"),
            "Rust FTS5 search handles special characters cleanly.\n",
        )
        .unwrap();

        let db_path = root.join("knowledge.sqlite");
        let mut store = KnowledgeStore::open(&db_path).unwrap();
        store.index_directory(&docs_dir).unwrap();

        let hits = store
            .search(r#"*** "unclosed (FTS5:Rust) NOT AND OR ^~ [] {}"#, 5)
            .unwrap();
        assert_eq!(hits.len(), 1);
        assert!(hits[0].snippet.contains("FTS5"));

        let empty_hits = store.search("!!! ??? *** \"\"\" ()", 5).unwrap();
        assert!(empty_hits.is_empty());
        assert!(format_rag_context(&empty_hits).is_empty());

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn cosine_similarity_handles_standard_and_edge_cases() {
        let identical = cosine_similarity(&[1.0, 2.0, 3.0], &[1.0, 2.0, 3.0]);
        assert!((identical - 1.0).abs() < 1e-9);

        let orthogonal = cosine_similarity(&[1.0, 0.0], &[0.0, 1.0]);
        assert!(orthogonal.abs() < 1e-9);

        let opposite = cosine_similarity(&[1.0, 0.0], &[-1.0, 0.0]);
        assert!((opposite + 1.0).abs() < 1e-9);

        assert_eq!(cosine_similarity(&[], &[]), 0.0);
        assert_eq!(cosine_similarity(&[1.0, 2.0], &[1.0]), 0.0);
        assert_eq!(cosine_similarity(&[0.0, 0.0], &[1.0, 2.0]), 0.0);
    }

    #[test]
    fn rrf_fuse_combines_bm25_and_thai_vector_hits() {
        let bm25_ids = vec![
            "docs/sql_safety.md".to_string(),
            "docs/architecture.md".to_string(),
        ];
        // Simulates a Thai query hitting a Thai-only doc via vector search plus a shared doc
        let vec_ids = vec![
            "docs/คู่มือ-sql.md".to_string(),
            "docs/sql_safety.md".to_string(),
        ];

        let fused = rrf_fuse(&bm25_ids, &vec_ids, 60.0);
        assert_eq!(fused.len(), 3);

        // Shared doc appears in both lists so it must rank #1
        assert_eq!(fused[0].0, "docs/sql_safety.md");
        let expected_shared = (1.0 / 61.0) + (1.0 / 62.0);
        assert!((fused[0].1 - expected_shared).abs() < 1e-12);

        // Thai-only vector hit at rank 0 gets 1/61, beating BM25-only rank 1 (1/62)
        assert_eq!(fused[1].0, "docs/คู่มือ-sql.md");
        assert!((fused[1].1 - (1.0 / 61.0)).abs() < 1e-12);

        assert_eq!(fused[2].0, "docs/architecture.md");
        assert!((fused[2].1 - (1.0 / 62.0)).abs() < 1e-12);
    }

    #[test]
    fn format_rag_context_uses_numbered_citations() {
        let hits = vec![
            RagHit {
                path: "docs/sql_safety.md".to_string(),
                title: "SQL Safety Guide".to_string(),
                snippet: "Validate queries with [sqlparser].".to_string(),
                score: 0.032,
                source_mode: "hybrid".to_string(),
            },
            RagHit {
                path: "docs/thai_guide.md".to_string(),
                title: "คู่มือระบบ".to_string(),
                snippet: "แนวทางการตั้งค่าฐานข้อมูล".to_string(),
                score: 0.016,
                source_mode: "vector".to_string(),
            },
        ];

        let ctx = format_rag_context(&hits);
        assert!(ctx.contains("[1] SQL Safety Guide (docs/sql_safety.md)"));
        assert!(ctx.contains("Validate queries with [sqlparser]."));
        assert!(ctx.contains("[2] คู่มือระบบ (docs/thai_guide.md)"));
        assert!(ctx.contains("แนวทางการตั้งค่าฐานข้อมูล"));
    }

    #[test]
    fn rag_hit_defaults_source_mode_to_bm25() {
        let raw = r#"{"path":"a.md","title":"A","snippet":"s","score":-1.0}"#;
        let hit: RagHit = serde_json::from_str(raw).unwrap();
        assert_eq!(hit.source_mode, "bm25");
    }

    #[test]
    fn extract_title_prefers_frontmatter_then_heading_then_stem() {
        let with_fm = "---\ntitle: Frontmatter Title\n---\n# Heading Title\nBody";
        assert_eq!(
            extract_title(Path::new("notes/fallback.md"), with_fm),
            "Frontmatter Title"
        );

        let with_heading = "---\n# comment in yaml\ntags: [a]\n---\n# Heading Title\nBody";
        assert_eq!(
            extract_title(Path::new("notes/fallback.md"), with_heading),
            "Heading Title"
        );

        let plain = "No heading here, just body text.";
        assert_eq!(
            extract_title(Path::new("notes/fallback.md"), plain),
            "fallback"
        );
    }

    #[test]
    fn wiki_nodes_edges_project_filtering_and_backlinks() {
        let root = make_temp_dir("wiki_graph");
        let db_path = root.join("knowledge.sqlite");
        let store = KnowledgeStore::open(&db_path).unwrap();

        // Insert a wiki page BEFORE its target exists -> creates unresolved wikilink:<slug>
        store
            .upsert_wiki_node_and_edges(
                "notes/alpha.md",
                "---\ntitle: Alpha Guide\nprojects: [proj-a]\ntags: [rust, sql]\nsources: [sources/spec.txt]\n---\n# Alpha\n\nSee [[Beta Concept]] and [[sources/spec.txt|Spec]].\n",
                100,
            )
            .unwrap();

        // Insert the target page afterwards
        store
            .upsert_wiki_node_and_edges(
                "concepts/beta.md",
                "---\ntitle: Beta Concept\nkind: concept\nscope: shared\n---\n# Beta Concept\n\nLinks back to [[Alpha Guide]].\n",
                200,
            )
            .unwrap();

        // Insert a project-b only page
        store
            .upsert_wiki_node_and_edges(
                "notes/gamma.md",
                "---\ntitle: Gamma\nprojects: [proj-b]\n---\nGamma only belongs to proj-b.\n",
                300,
            )
            .unwrap();

        // Insert index.md with older timestamp to verify index sorts first
        store
            .upsert_wiki_node_and_edges(
                "index.md",
                "# Knowledge Index\n\nOverview of [[Alpha Guide]] and [[Beta Concept]].\n",
                50,
            )
            .unwrap();

        // Insert source file
        store
            .upsert_wiki_node_and_edges(
                "sources/spec.txt",
                "Raw specification text for alpha.",
                150,
            )
            .unwrap();

        // Verify list_projects
        assert_eq!(
            store.list_projects().unwrap(),
            vec!["proj-a".to_string(), "proj-b".to_string()]
        );

        // Verify unfiltered list_wiki_nodes ordering: index.md first, then updated_at DESC
        let all = store.list_wiki_nodes(None).unwrap();
        assert_eq!(all.len(), 5);
        assert_eq!(all[0].path, "index.md");
        assert_eq!(all[0].kind, "index");
        assert_eq!(all[1].path, "notes/gamma.md");
        assert_eq!(all[1].scope, "project:proj-b");
        assert_eq!(all[2].path, "concepts/beta.md");
        assert_eq!(all[2].kind, "concept");
        assert_eq!(all[3].path, "sources/spec.txt");
        assert_eq!(all[3].kind, "source");
        assert_eq!(all[4].path, "notes/alpha.md");
        assert_eq!(all[4].scope, "project:proj-a");

        // Verify project filtering: proj-a sees shared + proj-a (excludes proj-b's gamma.md)
        let proj_a_nodes = store.list_wiki_nodes(Some("proj-a")).unwrap();
        let proj_a_paths: Vec<&str> = proj_a_nodes.iter().map(|n| n.path.as_str()).collect();
        assert!(proj_a_paths.contains(&"index.md"));
        assert!(proj_a_paths.contains(&"notes/alpha.md"));
        assert!(proj_a_paths.contains(&"concepts/beta.md"));
        assert!(proj_a_paths.contains(&"sources/spec.txt"));
        assert!(!proj_a_paths.contains(&"notes/gamma.md"));

        // Verify backlinks for Beta Concept (matched both unresolved wikilink:beta-concept from alpha.md and resolved path from index.md)
        let beta_backlinks = store.get_wiki_backlinks("concepts/beta.md").unwrap();
        let beta_srcs: Vec<&str> = beta_backlinks.iter().map(|b| b.src_path.as_str()).collect();
        assert_eq!(beta_srcs, vec!["index.md", "notes/alpha.md"]);

        // Verify backlinks for sources/spec.txt include both source_of and wikilink from notes/alpha.md
        let spec_backlinks = store.get_wiki_backlinks("sources/spec.txt").unwrap();
        assert!(
            spec_backlinks
                .iter()
                .any(|b| b.src_path == "notes/alpha.md" && b.edge_type == "source_of")
        );
        assert!(
            spec_backlinks
                .iter()
                .any(|b| b.src_path == "notes/alpha.md" && b.edge_type == "wikilink")
        );

        // Verify delete_wiki_node removes node and its outgoing edges
        store.delete_wiki_node("notes/alpha.md").unwrap();
        let beta_backlinks_after = store.get_wiki_backlinks("concepts/beta.md").unwrap();
        assert_eq!(beta_backlinks_after.len(), 1);
        assert_eq!(beta_backlinks_after[0].src_path, "index.md");

        let _ = fs::remove_dir_all(&root);
    }

    #[tokio::test]
    async fn sync_directory_populates_backfills_and_deletes_wiki_nodes() {
        let root = make_temp_dir("wiki_sync");
        let docs_dir = root.join("docs");
        fs::create_dir_all(docs_dir.join("sources")).unwrap();

        fs::write(docs_dir.join("index.md"), "# Hub\n\nSee [[Guide]].\n").unwrap();
        fs::write(
            docs_dir.join("guide.md"),
            "---\ntitle: Guide\nprojects: [omega]\n---\n# Guide\n\nUses [[sources/raw.txt]].\n",
        )
        .unwrap();
        fs::write(docs_dir.join("sources/raw.txt"), "Source material.").unwrap();

        let mut store = KnowledgeStore::open(&root.join("rag.db")).unwrap();
        store
            .sync_directory(&docs_dir, Some("http://127.0.0.1:9"), "bge-m3")
            .await
            .unwrap();

        let nodes = store.list_wiki_nodes(None).unwrap();
        assert_eq!(nodes.len(), 3);
        assert_eq!(nodes[0].path, "index.md");

        // Simulate legacy DB where wiki_nodes was cleared while doc_meta remains
        store.conn.execute("DELETE FROM wiki_nodes", []).unwrap();
        assert!(store.list_wiki_nodes(None).unwrap().is_empty());

        let report = store
            .sync_directory(&docs_dir, Some("http://127.0.0.1:9"), "bge-m3")
            .await
            .unwrap();
        assert_eq!(report.indexed, 0);
        assert_eq!(report.unchanged, 3);
        assert_eq!(store.list_wiki_nodes(None).unwrap().len(), 3);

        // Removing a file removes its wiki_node
        fs::remove_file(docs_dir.join("guide.md")).unwrap();
        store
            .sync_directory(&docs_dir, Some("http://127.0.0.1:9"), "bge-m3")
            .await
            .unwrap();
        let remaining: Vec<String> = store
            .list_wiki_nodes(None)
            .unwrap()
            .into_iter()
            .map(|n| n.path)
            .collect();
        assert_eq!(remaining, vec!["index.md", "sources/raw.txt"]);

        let _ = fs::remove_dir_all(&root);
    }
}
