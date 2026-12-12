//! Split documents into overlapping chunks, embed them in batches, and score a query
//! against every chunk so long documents are searchable beyond their first page.

use std::collections::HashMap;
use std::time::Duration;

use anyhow::{Context, Result, bail};
use reqwest::Client;
use rusqlite::params;
use serde::Deserialize;

use super::{
    KnowledgeStore, StoredEmbedding, cosine_similarity, fetch_ollama_embedding_with_timeout,
};

/// Target chunk size in characters (≈300 tokens of English, fewer of Thai).
pub(crate) const CHUNK_CHARS: usize = 1200;
/// Characters repeated from the end of the previous chunk so a sentence split across a
/// boundary is still findable.
pub(crate) const CHUNK_OVERLAP: usize = 200;
/// Hard cap per document so one huge file can't stall indexing.
pub(crate) const MAX_CHUNKS_PER_DOC: usize = 200;
/// How much of the best chunk goes into the chat prompt as context.
pub(crate) const CONTEXT_CHARS: usize = 900;
const EMBED_BATCH: usize = 16;
const BATCH_TIMEOUT_SECS: u64 = 120;

/// Split text into chunks of about [`CHUNK_CHARS`], preferring paragraph, then line,
/// then sentence boundaries, with [`CHUNK_OVERLAP`] characters of overlap.
pub fn chunk_text(body: &str) -> Vec<String> {
    let body = body.replace("\r\n", "\n");
    let mut pieces: Vec<String> = Vec::new();
    for block in body.split("\n\n").map(str::trim).filter(|b| !b.is_empty()) {
        if block.chars().count() <= CHUNK_CHARS {
            pieces.push(block.to_string());
        } else {
            pieces.extend(split_long(block));
        }
    }

    let mut chunks: Vec<String> = Vec::new();
    let mut current = String::new();
    for piece in pieces {
        let would_be = current.chars().count() + piece.chars().count() + 2;
        if !current.is_empty() && would_be > CHUNK_CHARS {
            let overlap = tail_chars(&current, CHUNK_OVERLAP);
            chunks.push(std::mem::take(&mut current));
            if chunks.len() >= MAX_CHUNKS_PER_DOC {
                return chunks;
            }
            current = overlap;
        }
        if !current.is_empty() {
            current.push_str("\n\n");
        }
        current.push_str(&piece);
    }
    if !current.trim().is_empty() && chunks.len() < MAX_CHUNKS_PER_DOC {
        // drop a final chunk that is only the overlap of the previous one
        let is_only_overlap = chunks
            .last()
            .is_some_and(|last| last.ends_with(current.trim()));
        if !is_only_overlap {
            chunks.push(current);
        }
    }
    chunks
}

/// Break one oversized block at line ends, then sentence ends, then whitespace, and
/// finally at a hard character limit (Thai text has no spaces between words).
fn split_long(block: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut rest: &str = block;
    while rest.chars().count() > CHUNK_CHARS {
        let window_end = byte_index(rest, CHUNK_CHARS);
        let window = &rest[..window_end];
        let min_cut = byte_index(rest, CHUNK_CHARS / 2);
        let cut = ["\n", ". ", "? ", "! ", "。", " "]
            .iter()
            .filter_map(|sep| window.rfind(sep).map(|i| i + sep.len()))
            .find(|&i| i >= min_cut)
            .unwrap_or(window_end);
        out.push(rest[..cut].trim().to_string());
        rest = &rest[cut..];
    }
    if !rest.trim().is_empty() {
        out.push(rest.trim().to_string());
    }
    out
}

/// Byte offset of the `n`th character (or the end of the string).
fn byte_index(s: &str, n: usize) -> usize {
    s.char_indices().nth(n).map(|(i, _)| i).unwrap_or(s.len())
}

/// Last `n` characters, starting at a word boundary when there is one nearby.
fn tail_chars(s: &str, n: usize) -> String {
    let total = s.chars().count();
    if total <= n {
        return s.to_string();
    }
    let start = byte_index(s, total - n);
    let tail = &s[start..];
    match tail.find(char::is_whitespace) {
        Some(i) if i < n / 3 => tail[i..].trim_start().to_string(),
        _ => tail.to_string(),
    }
}

fn vector_to_blob(v: &[f32]) -> Vec<u8> {
    v.iter().flat_map(|x| x.to_le_bytes()).collect()
}

fn blob_to_vector(b: &[u8]) -> Vec<f32> {
    b.chunks_exact(4)
        .map(|c| f32::from_le_bytes([c[0], c[1], c[2], c[3]]))
        .collect()
}

#[derive(Deserialize)]
struct BatchResponse {
    #[serde(default)]
    embeddings: Vec<Vec<f32>>,
}

/// Embed many texts with Ollama's batch `/api/embed`, falling back to one request per
/// text for servers that only support the single-input form.
pub(crate) async fn embed_batch(
    host: &str,
    model: &str,
    texts: &[String],
) -> Result<Vec<Vec<f32>>> {
    let client = Client::builder()
        .timeout(Duration::from_secs(BATCH_TIMEOUT_SECS))
        .build()
        .context("failed to build HTTP client for embeddings")?;
    let mut out = Vec::with_capacity(texts.len());
    for batch in texts.chunks(EMBED_BATCH) {
        let resp = client
            .post(format!("{}/api/embed", host.trim_end_matches('/')))
            .json(&serde_json::json!({ "model": model, "input": batch }))
            .send()
            .await;
        let parsed = match resp {
            Ok(r) if r.status().is_success() => r.json::<BatchResponse>().await.ok(),
            Ok(r) if r.status().as_u16() == 404 => {
                // model missing → let the single-text path produce the clear error
                None
            }
            Ok(_) | Err(_) => None,
        };
        match parsed {
            Some(p)
                if p.embeddings.len() == batch.len()
                    && p.embeddings.iter().all(|v| !v.is_empty()) =>
            {
                out.extend(p.embeddings)
            }
            _ => {
                for text in batch {
                    out.push(
                        fetch_ollama_embedding_with_timeout(host, model, text, BATCH_TIMEOUT_SECS)
                            .await?,
                    );
                }
            }
        }
    }
    if out.len() != texts.len() {
        bail!(
            "Ollama returned {} embeddings for {} chunks",
            out.len(),
            texts.len()
        );
    }
    Ok(out)
}

impl KnowledgeStore {
    pub(crate) fn ensure_chunk_table(&self) -> Result<()> {
        self.conn
            .execute_batch(
                "CREATE TABLE IF NOT EXISTS doc_chunks (
                     path TEXT NOT NULL,
                     model TEXT NOT NULL,
                     chunk_index INTEGER NOT NULL,
                     text TEXT NOT NULL,
                     vector BLOB NOT NULL,
                     PRIMARY KEY (path, model, chunk_index)
                 );",
            )
            .context("failed to create doc_chunks table")
    }

    /// Replace a document's chunks for `model`.
    pub(crate) fn store_chunks(
        &mut self,
        path: &str,
        model: &str,
        chunks: &[String],
        vectors: &[Vec<f32>],
    ) -> Result<()> {
        let tx = self.conn.transaction()?;
        tx.execute(
            "DELETE FROM doc_chunks WHERE path = ?1 AND model = ?2",
            params![path, model],
        )?;
        for (i, (text, vector)) in chunks.iter().zip(vectors).enumerate() {
            tx.execute(
                "INSERT INTO doc_chunks (path, model, chunk_index, text, vector) VALUES (?1, ?2, ?3, ?4, ?5)",
                params![path, model, i as i64, text, vector_to_blob(vector)],
            )?;
        }
        // whole-document vectors from older versions are superseded by the chunks
        tx.execute("DELETE FROM doc_embeddings WHERE path = ?1", params![path])?;
        tx.commit()?;
        Ok(())
    }

    pub(crate) fn has_chunks(&self, model: &str) -> Result<bool> {
        self.ensure_chunk_table()?;
        Ok(self
            .conn
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM doc_chunks WHERE model = ?1)",
                params![model],
                |r| r.get::<_, bool>(0),
            )
            .unwrap_or(false))
    }

    /// Score every chunk against `query_vec`; keep each document's best chunk.
    /// The chunk text becomes the hit's snippet, i.e. the context chat sees.
    pub(crate) fn best_chunks(
        &self,
        model: &str,
        query_vec: &[f32],
    ) -> Result<Vec<(StoredEmbedding, f64)>> {
        let mut titles: HashMap<String, String> = HashMap::new();
        if let Ok(mut stmt) = self.conn.prepare("SELECT path, title FROM doc_meta") {
            let rows =
                stmt.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))?;
            titles.extend(rows.filter_map(|r| r.ok()));
        }

        let mut stmt = self
            .conn
            .prepare("SELECT path, text, vector FROM doc_chunks WHERE model = ?1")?;
        let rows = stmt.query_map(params![model], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, Vec<u8>>(2)?,
            ))
        })?;

        let mut best: HashMap<String, (String, f64)> = HashMap::new();
        for row in rows {
            let (path, text, blob) = row?;
            let sim = cosine_similarity(query_vec, &blob_to_vector(&blob));
            if !sim.is_finite() || sim <= 0.0 {
                continue;
            }
            match best.get(&path) {
                Some((_, s)) if *s >= sim => {}
                _ => {
                    best.insert(path, (text, sim));
                }
            }
        }

        let mut out: Vec<(StoredEmbedding, f64)> = best
            .into_iter()
            .map(|(path, (text, sim))| {
                let title = titles.get(&path).cloned().unwrap_or_else(|| {
                    std::path::Path::new(&path)
                        .file_stem()
                        .map(|s| s.to_string_lossy().into_owned())
                        .unwrap_or_default()
                });
                (
                    StoredEmbedding {
                        snippet: super::truncate_chars(text.trim(), CONTEXT_CHARS),
                        path,
                        title,
                        vector: Vec::new(),
                    },
                    sim,
                )
            })
            .collect();
        out.sort_by(|a, b| b.1.total_cmp(&a.1).then_with(|| a.0.path.cmp(&b.0.path)));
        Ok(out)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn short_text_is_one_chunk() {
        assert_eq!(
            chunk_text("# Title\n\nShort body."),
            vec!["# Title\n\nShort body."]
        );
        assert!(chunk_text("   \n\n  ").is_empty());
    }

    #[test]
    fn paragraphs_pack_into_bounded_overlapping_chunks() {
        let para = "word ".repeat(100); // 500 chars
        let body = (0..10)
            .map(|i| format!("Para {i}: {para}"))
            .collect::<Vec<_>>()
            .join("\n\n");
        let chunks = chunk_text(&body);
        assert!(chunks.len() >= 4, "got {}", chunks.len());
        for c in &chunks {
            assert!(
                c.chars().count() <= CHUNK_CHARS + CHUNK_OVERLAP + 2,
                "{}",
                c.chars().count()
            );
        }
        // every paragraph survives somewhere
        for i in 0..10 {
            assert!(chunks.iter().any(|c| c.contains(&format!("Para {i}:"))));
        }
        // consecutive chunks share text (overlap)
        let tail: String = chunks[0]
            .chars()
            .rev()
            .take(40)
            .collect::<String>()
            .chars()
            .rev()
            .collect();
        assert!(chunks[1].contains(tail.trim()), "no overlap");
    }

    #[test]
    fn thai_without_spaces_is_hard_split_on_char_boundaries() {
        let thai = "การทดสอบภาษาไทย".repeat(200); // ~3000 chars, no spaces
        let chunks = chunk_text(&thai);
        assert!(chunks.len() >= 3);
        assert!(
            chunks
                .iter()
                .all(|c| c.chars().count() <= CHUNK_CHARS + CHUNK_OVERLAP + 2)
        );
        let joined: usize = chunks.iter().map(|c| c.chars().count()).sum();
        assert!(joined >= thai.chars().count(), "no text lost");
    }

    #[test]
    fn chunk_count_is_capped() {
        let huge = "x".repeat(CHUNK_CHARS * (MAX_CHUNKS_PER_DOC + 50));
        assert_eq!(chunk_text(&huge).len(), MAX_CHUNKS_PER_DOC);
    }

    #[test]
    fn vectors_roundtrip_through_blob() {
        let v = vec![0.5f32, -1.25, 3.0];
        assert_eq!(blob_to_vector(&vector_to_blob(&v)), v);
    }
}
