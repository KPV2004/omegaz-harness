//! Incremental knowledge indexing + status for the Knowledge page.
//!
//! Each file's (mtime, size) is remembered in `doc_meta`; unchanged files are skipped,
//! changed ones are re-indexed and re-embedded, and files that disappeared are removed
//! from every table. Embedding failures are reported instead of silently ignored.

use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::time::{Duration, UNIX_EPOCH};

use anyhow::{Context, Result};
use rusqlite::params;
use serde::{Deserialize, Serialize};

use super::chunk::{chunk_text, embed_batch};
use super::{
    KnowledgeStore, collect_indexable_files, default_embed_model, extract_title, relative_path,
    resolve_ollama_host,
};

/// PDFs are flattened to text; cap what we keep per document.
const MAX_PDF_CHARS: usize = 200_000;

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct SyncReport {
    /// files (re)indexed in this run because they were new or changed
    pub indexed: usize,
    pub unchanged: usize,
    /// files removed from the index because they no longer exist
    pub removed: usize,
    /// embeddings created in this run
    pub embedded: usize,
    /// documents in the index after the run
    pub total: usize,
    /// documents that have an embedding for the current model
    pub embedded_total: usize,
    /// why embedding stopped (Ollama offline, model not pulled…)
    pub embed_error: Option<String>,
    /// chunks embedded in this run
    pub chunks: usize,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DocStatus {
    /// path relative to the knowledge folder
    pub path: String,
    pub absolute_path: String,
    pub title: String,
    pub size: u64,
    /// seconds since epoch
    pub modified: u64,
    /// in the keyword index with the current file contents
    pub indexed: bool,
    /// has an embedding for the current model
    pub embedded: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct EmbeddingHealth {
    pub host: String,
    pub model: String,
    /// Ollama answered
    pub reachable: bool,
    /// the embedding model is pulled
    pub installed: bool,
    pub error: Option<String>,
}

/// Read a knowledge document as text (md / txt directly, pdf via text extraction).
pub fn read_document(path: &Path) -> Option<String> {
    let ext = path
        .extension()
        .and_then(|e| e.to_str())
        .map(str::to_ascii_lowercase)
        .unwrap_or_default();
    if ext == "pdf" {
        let chunks = crate::research::chunk_pdf_file(path, 4_000).ok()?;
        let mut text = chunks
            .into_iter()
            .map(|c| c.excerpt)
            .collect::<Vec<_>>()
            .join("\n\n");
        if text.len() > MAX_PDF_CHARS {
            text = super::truncate_chars(&text, MAX_PDF_CHARS);
        }
        (!text.trim().is_empty()).then_some(text)
    } else {
        fs::read_to_string(path).ok()
    }
}

fn fingerprint(path: &Path) -> Option<(i64, i64)> {
    let meta = fs::metadata(path).ok()?;
    let mtime = meta
        .modified()
        .ok()?
        .duration_since(UNIX_EPOCH)
        .unwrap_or(Duration::ZERO)
        .as_secs() as i64;
    Some((mtime, meta.len() as i64))
}

fn list_files(dir: &Path) -> Result<Vec<PathBuf>> {
    let mut files = Vec::new();
    if dir.exists() {
        collect_indexable_files(dir, &mut files)?;
    }
    files.sort();
    Ok(files)
}

impl KnowledgeStore {
    fn ensure_meta_table(&self) -> Result<()> {
        self.conn
            .execute_batch(
                "CREATE TABLE IF NOT EXISTS doc_meta (
                     path TEXT PRIMARY KEY,
                     mtime INTEGER NOT NULL,
                     size INTEGER NOT NULL,
                     title TEXT NOT NULL
                 );",
            )
            .context("failed to create doc_meta table")
    }

    fn known_fingerprints(&self) -> Result<HashMap<String, (i64, i64)>> {
        let mut stmt = self
            .conn
            .prepare("SELECT path, mtime, size FROM doc_meta")?;
        let rows = stmt.query_map([], |r| Ok((r.get::<_, String>(0)?, (r.get(1)?, r.get(2)?))))?;
        Ok(rows.filter_map(|r| r.ok()).collect())
    }

    /// Documents whose chunks are embedded with `model`.
    fn embedded_paths(&self, model: &str) -> Result<HashSet<String>> {
        self.ensure_chunk_table()?;
        let mut stmt = self
            .conn
            .prepare("SELECT DISTINCT path FROM doc_chunks WHERE model = ?1")?;
        let rows = stmt.query_map(params![model], |r| r.get::<_, String>(0))?;
        Ok(rows.filter_map(|r| r.ok()).collect())
    }

    fn all_indexed_paths(&self) -> Result<HashSet<String>> {
        let mut out = HashSet::new();
        for sql in [
            "SELECT path FROM doc_meta",
            "SELECT path FROM docs_fts",
            "SELECT path FROM doc_embeddings",
            "SELECT path FROM doc_chunks",
        ] {
            let mut stmt = self.conn.prepare(sql)?;
            let rows = stmt.query_map([], |r| r.get::<_, String>(0))?;
            out.extend(rows.filter_map(|r| r.ok()));
        }
        Ok(out)
    }

    fn existing_wiki_paths(&self) -> Result<HashSet<String>> {
        let mut stmt = self.conn.prepare("SELECT path FROM wiki_nodes")?;
        let rows = stmt.query_map([], |r| r.get::<_, String>(0))?;
        Ok(rows.filter_map(|r| r.ok()).collect())
    }

    fn remove_path(&self, path: &str) -> Result<()> {
        for sql in [
            "DELETE FROM docs_fts WHERE path = ?1",
            "DELETE FROM doc_embeddings WHERE path = ?1",
            "DELETE FROM doc_chunks WHERE path = ?1",
            "DELETE FROM doc_meta WHERE path = ?1",
        ] {
            self.conn.execute(sql, params![path])?;
        }
        Ok(())
    }

    /// Bring the index in line with `dir`: index new/changed files, drop deleted ones,
    /// and embed whatever lacks an embedding for `embed_model`.
    pub async fn sync_directory(
        &mut self,
        dir: &Path,
        ollama_host: Option<&str>,
        embed_model: &str,
    ) -> Result<SyncReport> {
        self.ensure_meta_table()?;
        self.ensure_chunk_table()?;
        let model = if embed_model.trim().is_empty() {
            default_embed_model()
        } else {
            embed_model.trim().to_string()
        };
        let host = resolve_ollama_host(ollama_host);

        let files = list_files(dir)?;
        let current: HashSet<String> = files
            .iter()
            .map(|p| p.to_string_lossy().into_owned())
            .collect();
        let current_rel: HashSet<String> = files.iter().map(|p| relative_path(dir, p)).collect();

        let mut report = SyncReport::default();
        for stale in self.all_indexed_paths()?.difference(&current) {
            self.remove_path(stale)?;
            let stale_rel = relative_path(dir, Path::new(stale));
            self.delete_wiki_node(&stale_rel)?;
            report.removed += 1;
        }
        for stale_wiki in self.existing_wiki_paths()?.difference(&current_rel) {
            self.delete_wiki_node(stale_wiki)?;
        }

        let known = self.known_fingerprints()?;
        let mut embedded = self.embedded_paths(&model)?;
        let existing_wiki = self.existing_wiki_paths()?;

        for file in &files {
            let path_str = file.to_string_lossy().into_owned();
            let rel_path = relative_path(dir, file);
            let Some(fp) = fingerprint(file) else {
                continue;
            };
            let changed = known.get(&path_str) != Some(&fp);
            let needs_embedding = changed || !embedded.contains(&path_str);
            let needs_wiki_backfill = !existing_wiki.contains(&rel_path);
            if !changed && !needs_embedding && !needs_wiki_backfill {
                report.unchanged += 1;
                continue;
            }

            let Some(body) = read_document(file) else {
                // unreadable (e.g. a scanned PDF with no text): keep it out of the index
                self.remove_path(&path_str)?;
                self.delete_wiki_node(&rel_path)?;
                continue;
            };
            let title = extract_title(file, &body);

            if changed {
                self.conn
                    .execute("DELETE FROM docs_fts WHERE path = ?1", params![&path_str])?;
                self.conn.execute(
                    "INSERT INTO docs_fts (path, title, body) VALUES (?1, ?2, ?3)",
                    params![&path_str, &title, &body],
                )?;
                self.conn.execute(
                    "INSERT OR REPLACE INTO doc_meta (path, mtime, size, title) VALUES (?1, ?2, ?3, ?4)",
                    params![&path_str, fp.0, fp.1, &title],
                )?;
                // the old vectors describe the old text
                self.conn.execute(
                    "DELETE FROM doc_embeddings WHERE path = ?1",
                    params![&path_str],
                )?;
                self.conn
                    .execute("DELETE FROM doc_chunks WHERE path = ?1", params![&path_str])?;
                embedded.remove(&path_str);
                self.upsert_wiki_node_and_edges(&rel_path, &body, fp.0)?;
                report.indexed += 1;
            } else {
                if needs_wiki_backfill {
                    self.upsert_wiki_node_and_edges(&rel_path, &body, fp.0)?;
                }
                report.unchanged += 1;
            }

            // stop embedding after the first failure; keyword search still works
            if needs_embedding && report.embed_error.is_none() {
                let chunks = chunk_text(&body);
                // the title gives each chunk context ("which document is this from?")
                let inputs: Vec<String> =
                    chunks.iter().map(|c| format!("{title}\n\n{c}")).collect();
                if inputs.is_empty() {
                    continue;
                }
                match embed_batch(&host, &model, &inputs).await {
                    Ok(vectors) => {
                        self.store_chunks(&path_str, &model, &chunks, &vectors)?;
                        embedded.insert(path_str.clone());
                        report.embedded += 1;
                        report.chunks += chunks.len();
                    }
                    Err(e) => report.embed_error = Some(format!("{e:#}")),
                }
            }
        }

        report.total = self
            .conn
            .query_row("SELECT COUNT(*) FROM doc_meta", [], |r| r.get::<_, i64>(0))?
            as usize;
        report.embedded_total = files
            .iter()
            .filter(|f| embedded.contains(f.to_string_lossy().as_ref()))
            .count();
        Ok(report)
    }

    /// Per-file status for the Knowledge page (does not modify the index).
    pub fn document_status(&self, dir: &Path, embed_model: &str) -> Result<Vec<DocStatus>> {
        self.ensure_meta_table()?;
        let model = if embed_model.trim().is_empty() {
            default_embed_model()
        } else {
            embed_model.trim().to_string()
        };
        let known = self.known_fingerprints()?;
        let embedded = self.embedded_paths(&model)?;
        let mut titles: HashMap<String, String> = HashMap::new();
        {
            let mut stmt = self.conn.prepare("SELECT path, title FROM doc_meta")?;
            let rows =
                stmt.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))?;
            titles.extend(rows.filter_map(|r| r.ok()));
        }

        let mut out = Vec::new();
        for file in list_files(dir)? {
            let abs = file.to_string_lossy().into_owned();
            let fp = fingerprint(&file).unwrap_or((0, 0));
            let indexed = known.get(&abs) == Some(&fp);
            let rel = file
                .strip_prefix(dir)
                .unwrap_or(&file)
                .to_string_lossy()
                .replace('\\', "/");
            let title = titles.get(&abs).cloned().unwrap_or_else(|| {
                file.file_stem()
                    .map(|s| s.to_string_lossy().into_owned())
                    .unwrap_or_default()
            });
            out.push(DocStatus {
                path: rel,
                title,
                size: fp.1.max(0) as u64,
                modified: fp.0.max(0) as u64,
                indexed,
                embedded: indexed && embedded.contains(&abs),
                absolute_path: abs,
            });
        }
        Ok(out)
    }
}

/// Is Ollama reachable and is the embedding model pulled?
pub async fn embedding_health(ollama_host: Option<&str>, embed_model: &str) -> EmbeddingHealth {
    let host = resolve_ollama_host(ollama_host);
    let model = if embed_model.trim().is_empty() {
        default_embed_model()
    } else {
        embed_model.trim().to_string()
    };
    let mut health = EmbeddingHealth {
        host: host.clone(),
        model: model.clone(),
        reachable: false,
        installed: false,
        error: None,
    };

    let client = match reqwest::Client::builder()
        .timeout(Duration::from_secs(3))
        .build()
    {
        Ok(c) => c,
        Err(e) => {
            health.error = Some(e.to_string());
            return health;
        }
    };
    let resp = match client.get(format!("{host}/api/tags")).send().await {
        Ok(r) => r,
        Err(_) => {
            health.error = Some(format!("Ollama is not running at {host}"));
            return health;
        }
    };
    health.reachable = true;

    #[derive(Deserialize)]
    struct Tags {
        #[serde(default)]
        models: Vec<Tag>,
    }
    #[derive(Deserialize)]
    struct Tag {
        name: String,
    }
    match resp.json::<Tags>().await {
        Ok(tags) => {
            // "bge-m3" matches "bge-m3:latest"
            health.installed = tags
                .models
                .iter()
                .any(|t| t.name == model || t.name.split(':').next() == Some(model.as_str()));
            if !health.installed {
                health.error = Some(format!("Embedding model `{model}` is not pulled"));
            }
        }
        Err(e) => health.error = Some(format!("Unexpected reply from Ollama: {e}")),
    }
    health
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp(tag: &str) -> PathBuf {
        let nanos = std::time::SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let dir = std::env::temp_dir().join(format!("omegaz-ksync-{tag}-{nanos}"));
        fs::create_dir_all(dir.join("notes")).unwrap();
        dir
    }

    // an Ollama host that refuses connections immediately
    const NO_OLLAMA: Option<&str> = Some("http://127.0.0.1:9");

    #[tokio::test]
    async fn sync_is_incremental_and_drops_deleted_files() {
        let root = temp("sync");
        let dir = root.join("notes");
        fs::write(dir.join("a.md"), "# Alpha\nrust ownership").unwrap();
        fs::write(dir.join("b.txt"), "beta notes about sqlite").unwrap();
        let mut store = KnowledgeStore::open(&root.join("rag.db")).unwrap();

        let first = store
            .sync_directory(&dir, NO_OLLAMA, "bge-m3")
            .await
            .unwrap();
        assert_eq!(
            (first.indexed, first.unchanged, first.removed, first.total),
            (2, 0, 0, 2)
        );
        assert_eq!(first.embedded, 0);
        assert!(
            first.embed_error.is_some(),
            "Ollama offline is reported, not hidden"
        );

        let second = store
            .sync_directory(&dir, NO_OLLAMA, "bge-m3")
            .await
            .unwrap();
        assert_eq!(
            (second.indexed, second.unchanged),
            (0, 2),
            "nothing re-indexed"
        );

        fs::remove_file(dir.join("b.txt")).unwrap();
        let third = store
            .sync_directory(&dir, NO_OLLAMA, "bge-m3")
            .await
            .unwrap();
        assert_eq!((third.removed, third.total), (1, 1));
        assert!(
            store.search("sqlite", 5).unwrap().is_empty(),
            "deleted file no longer found"
        );
        assert_eq!(store.search("ownership", 5).unwrap().len(), 1);

        let status = store.document_status(&dir, "bge-m3").unwrap();
        assert_eq!(status.len(), 1);
        assert_eq!(status[0].path, "a.md");
        assert_eq!(status[0].title, "Alpha");
        assert!(status[0].indexed && !status[0].embedded);

        let _ = fs::remove_dir_all(&root);
    }

    #[tokio::test]
    async fn changed_file_is_reindexed() {
        let root = temp("change");
        let dir = root.join("notes");
        let f = dir.join("a.md");
        fs::write(&f, "first version").unwrap();
        let mut store = KnowledgeStore::open(&root.join("rag.db")).unwrap();
        store.sync_directory(&dir, NO_OLLAMA, "m").await.unwrap();

        fs::write(&f, "second version with more words").unwrap(); // size changes
        let r = store.sync_directory(&dir, NO_OLLAMA, "m").await.unwrap();
        assert_eq!(r.indexed, 1);
        assert_eq!(store.search("second", 5).unwrap().len(), 1);
        assert!(store.search("first", 5).unwrap().is_empty());
        let _ = fs::remove_dir_all(&root);
    }

    /// Fake Ollama: a 3-d "embedding" that marks which fruit a text talks about.
    /// Accepts both `"input": "text"` and `"input": ["a", "b"]`.
    fn fake_ollama() -> String {
        use std::io::{BufRead, BufReader, Read, Write};
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = format!("http://{}", listener.local_addr().unwrap());
        std::thread::spawn(move || {
            for stream in listener.incoming() {
                let Ok(mut stream) = stream else { continue };
                let mut reader = BufReader::new(stream.try_clone().unwrap());
                let mut len = 0usize;
                loop {
                    let mut line = String::new();
                    if reader.read_line(&mut line).unwrap_or(0) == 0 || line == "\r\n" {
                        break;
                    }
                    if let Some(v) = line.to_ascii_lowercase().strip_prefix("content-length:") {
                        len = v.trim().parse().unwrap_or(0);
                    }
                }
                let mut body = vec![0u8; len];
                let _ = reader.read_exact(&mut body);
                let req: serde_json::Value = serde_json::from_slice(&body).unwrap_or_default();
                let embed = |t: &str| {
                    let t = t.to_lowercase();
                    let a = (t.contains("apple") || t.contains("fruit-a")) as u8 as f32;
                    let b = (t.contains("banana") || t.contains("fruit-b")) as u8 as f32;
                    vec![a, b, 0.01]
                };
                let embeddings: Vec<Vec<f32>> = match &req["input"] {
                    serde_json::Value::Array(items) => items
                        .iter()
                        .map(|i| embed(i.as_str().unwrap_or("")))
                        .collect(),
                    other => vec![embed(other.as_str().unwrap_or(""))],
                };
                let out = serde_json::json!({ "embeddings": embeddings }).to_string();
                let resp = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{out}",
                    out.len()
                );
                let _ = stream.write_all(resp.as_bytes());
            }
        });
        addr
    }

    #[tokio::test]
    async fn long_documents_are_found_by_their_later_chunks() {
        let root = temp("chunks");
        let dir = root.join("notes");
        // the relevant passage is ~6000 characters in, far past a single-vector cutoff
        let filler = "Unrelated setup notes about the build system. ".repeat(130);
        fs::write(
            dir.join("long.md"),
            format!("# Long guide\n\n{filler}\n\nThe banana section: ripen at room temperature."),
        )
        .unwrap();
        fs::write(dir.join("short.md"), "# Apples\n\nApple storage tips.").unwrap();
        let host = fake_ollama();
        let mut store = KnowledgeStore::open(&root.join("rag.db")).unwrap();

        let report = store
            .sync_directory(&dir, Some(&host), "fake")
            .await
            .unwrap();
        assert!(report.embed_error.is_none(), "{:?}", report.embed_error);
        assert_eq!(report.embedded, 2);
        assert!(
            report.chunks >= 6,
            "long doc split into chunks, got {}",
            report.chunks
        );

        // "fruit-b" has no keyword match, so this hit can only come from a chunk vector
        let hits = store
            .search_hybrid("fruit-b", 2, Some(&host), "fake")
            .await
            .unwrap();
        assert_eq!(hits[0].title, "Long guide");
        assert_eq!(hits[0].source_mode, "vector");
        assert!(
            hits[0].snippet.contains("ripen at room temperature"),
            "context is the matching chunk, not the start of the file: {}",
            hits[0].snippet
        );

        let status = store.document_status(&dir, "fake").unwrap();
        assert!(status.iter().all(|d| d.embedded));

        // unchanged files are not re-embedded
        let again = store
            .sync_directory(&dir, Some(&host), "fake")
            .await
            .unwrap();
        assert_eq!((again.embedded, again.chunks, again.unchanged), (0, 0, 2));
        let _ = fs::remove_dir_all(&root);
    }

    #[tokio::test]
    async fn offline_ollama_health() {
        let h = embedding_health(NO_OLLAMA, "bge-m3").await;
        assert!(!h.reachable && !h.installed);
        assert!(h.error.unwrap().contains("not running"));
    }
}
