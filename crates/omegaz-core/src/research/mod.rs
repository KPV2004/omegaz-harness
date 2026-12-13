//! Research sources: local files, PDFs and web pages split into numbered citation chunks,
//! web search discovery (`search`), and clean page extraction (`extract`).

pub mod extract;
pub mod pipeline;
pub mod search;

use anyhow::{Context, Result, bail};
use serde::{Deserialize, Serialize};
use std::fs;
use std::path::Path;
use std::time::Duration;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CitationChunk {
    pub id: usize,
    pub source: String,
    pub location: String,
    pub excerpt: String,
}

/// Read a UTF-8 local text/Markdown file and split it into citation chunks of
/// approximately `max_chars` characters along line boundaries.
pub fn chunk_local_file(path: &Path, max_chars: usize) -> Result<Vec<CitationChunk>> {
    let content = fs::read_to_string(path)
        .with_context(|| format!("Failed to read local file for research: {}", path.display()))?;

    let limit = max_chars.max(1);
    let source = path.display().to_string();
    let lines: Vec<&str> = content.lines().collect();

    if lines.is_empty() {
        return Ok(Vec::new());
    }

    let mut chunks = Vec::new();
    let mut current = String::new();
    let mut current_chars: usize = 0;
    let mut start_line: usize = 1;
    let mut end_line: usize = 0;

    for (idx, line) in lines.iter().enumerate() {
        let line_no = idx + 1;
        let line_chars = line.chars().count();
        let added_chars = if current.is_empty() {
            line_chars
        } else {
            line_chars + 1 // account for '\n'
        };

        if !current.is_empty() && current_chars + added_chars > limit {
            let trimmed = current.trim();
            if !trimmed.is_empty() {
                let id = chunks.len() + 1;
                chunks.push(CitationChunk {
                    id,
                    source: source.clone(),
                    location: format!("L{start_line}-L{end_line}"),
                    excerpt: trimmed.to_string(),
                });
            }
            current.clear();
            current_chars = 0;
            start_line = line_no;
        }

        if !current.is_empty() {
            current.push('\n');
            current_chars += 1;
        }
        current.push_str(line);
        current_chars += line_chars;
        end_line = line_no;
    }

    if !current.trim().is_empty() {
        let id = chunks.len() + 1;
        chunks.push(CitationChunk {
            id,
            source,
            location: format!("L{start_line}-L{end_line}"),
            excerpt: current.trim().to_string(),
        });
    }

    Ok(chunks)
}

/// Extract text from a local PDF file page-by-page using `lopdf` and split into
/// `CitationChunk`s with `"page N"` (or `"page N part K"` when a page is split).
pub fn chunk_pdf_file(path: &Path, max_chars: usize) -> Result<Vec<CitationChunk>> {
    let doc = lopdf::Document::load(path)
        .with_context(|| format!("Failed to load PDF file for research: {}", path.display()))?;

    let limit = max_chars.max(1);
    let source = path.display().to_string();
    let mut chunks = Vec::new();

    for (page_num, _page_id) in doc.get_pages() {
        let raw_text = doc.extract_text(&[page_num]).unwrap_or_default();
        let cleaned = collapse_whitespace(&raw_text);
        if cleaned.is_empty() {
            continue;
        }

        let parts = split_words_into_parts(&cleaned, limit);
        if parts.len() == 1 {
            let id = chunks.len() + 1;
            chunks.push(CitationChunk {
                id,
                source: source.clone(),
                location: format!("page {page_num}"),
                excerpt: parts.into_iter().next().unwrap_or_default(),
            });
        } else {
            for (idx, part) in parts.into_iter().enumerate() {
                let id = chunks.len() + 1;
                let k = idx + 1;
                chunks.push(CitationChunk {
                    id,
                    source: source.clone(),
                    location: format!("page {page_num} part {k}"),
                    excerpt: part,
                });
            }
        }
    }

    Ok(chunks)
}

/// Chunk any supported local file: dispatches `.pdf` (case-insensitive) to
/// `chunk_pdf_file`, and all other local text/Markdown files to `chunk_local_file`.
pub fn chunk_any_local_file(path: &Path, max_chars: usize) -> Result<Vec<CitationChunk>> {
    let is_pdf = path
        .extension()
        .and_then(|ext| ext.to_str())
        .map(|ext| ext.eq_ignore_ascii_case("pdf"))
        .unwrap_or(false);

    if is_pdf {
        chunk_pdf_file(path, max_chars)
    } else {
        chunk_local_file(path, max_chars)
    }
}

/// Strip HTML tags, `<script>` / `<style>` blocks, and HTML comments without external
/// dependencies, decoding common HTML entities and collapsing whitespace.
pub fn strip_html_tags(html: &str) -> String {
    let mut cleaned = String::with_capacity(html.len());
    let lower = html.to_ascii_lowercase();
    let bytes = html.as_bytes();
    let lower_bytes = lower.as_bytes();
    let len = bytes.len();
    let mut i = 0;

    while i < len {
        // HTML comment: <!-- ... -->
        if lower_bytes[i..].starts_with(b"<!--") {
            if let Some(end) = lower[i + 4..].find("-->") {
                i = i + 4 + end + 3;
                cleaned.push(' ');
                continue;
            } else {
                break;
            }
        }

        // <script ...> ... </script>
        if starts_with_tag(&lower_bytes[i..], b"<script") {
            if let Some(close_start) = find_closing_tag(&lower[i..], "</script") {
                i += close_start;
                if let Some(tag_end) = html[i..].find('>') {
                    i += tag_end + 1;
                } else {
                    break;
                }
                cleaned.push(' ');
                continue;
            } else {
                break;
            }
        }

        // <style ...> ... </style>
        if starts_with_tag(&lower_bytes[i..], b"<style") {
            if let Some(close_start) = find_closing_tag(&lower[i..], "</style") {
                i += close_start;
                if let Some(tag_end) = html[i..].find('>') {
                    i += tag_end + 1;
                } else {
                    break;
                }
                cleaned.push(' ');
                continue;
            } else {
                break;
            }
        }

        // Generic HTML tag: <...>
        if bytes[i] == b'<' {
            if let Some(tag_end) = html[i..].find('>') {
                i += tag_end + 1;
                cleaned.push(' ');
                continue;
            } else {
                break;
            }
        }

        // Normal UTF-8 character
        if let Some(ch) = html[i..].chars().next() {
            cleaned.push(ch);
            i += ch.len_utf8();
        } else {
            break;
        }
    }

    let decoded = decode_basic_entities(&cleaned);
    collapse_whitespace(&decoded)
}

/// Fetch a remote `http(s)://` URL, strip HTML tags, and split the text into
/// numbered `CitationChunk`s (`location: "chunk 1"`, etc.).
pub async fn fetch_url_chunks(url: &str, max_chars: usize) -> Result<Vec<CitationChunk>> {
    let trimmed = url.trim();
    if !(trimmed.starts_with("http://") || trimmed.starts_with("https://")) {
        bail!("URL must start with http:// or https://: {trimmed}");
    }

    let client = reqwest::Client::builder()
        .timeout(Duration::from_secs(30))
        .user_agent("omegaz-research/0.1")
        .build()
        .context("Failed to construct HTTP client for web research")?;

    let response = client
        .get(trimmed)
        .send()
        .await
        .with_context(|| format!("Failed to fetch URL: {trimmed}"))?
        .error_for_status()
        .with_context(|| format!("HTTP error while fetching URL: {trimmed}"))?;

    let body = response
        .text()
        .await
        .with_context(|| format!("Failed to read response body from URL: {trimmed}"))?;

    let markdown = page_markdown(&body);
    Ok(chunk_markdown(trimmed, &markdown, max_chars))
}

/// A fetched page as Markdown: its title as a heading, then the main content with
/// navigation, footers, sidebars and scripts removed (see [`extract`]).
pub fn page_markdown(html: &str) -> String {
    let body = extract::html_to_markdown(html);
    match extract::extract_title(html) {
        Some(title) if !body.starts_with("# ") => format!("# {title}\n\n{body}"),
        _ => body,
    }
}

/// Splits Markdown into chunks of about `max_chars` along paragraph and line boundaries
/// (a single over-long line is split by words), located as "chunk 1", "chunk 2"…
pub fn chunk_markdown(source: &str, markdown: &str, max_chars: usize) -> Vec<CitationChunk> {
    let limit = max_chars.max(1);
    let mut parts: Vec<String> = Vec::new();
    let mut current = String::new();
    let flush = |current: &mut String, parts: &mut Vec<String>| {
        let t = current.trim();
        if !t.is_empty() {
            parts.push(t.to_string());
        }
        current.clear();
    };
    for line in markdown.lines() {
        let line_len = line.chars().count();
        if line_len > limit {
            flush(&mut current, &mut parts);
            parts.extend(split_words_into_parts(line, limit));
            continue;
        }
        let cur_len = current.chars().count();
        // prefer to break at a blank line once the chunk is reasonably full
        let at_paragraph_break = line.trim().is_empty() && cur_len > limit / 2;
        if cur_len + line_len + 1 > limit || at_paragraph_break {
            flush(&mut current, &mut parts);
        }
        if !current.is_empty() {
            current.push('\n');
        }
        current.push_str(line);
    }
    flush(&mut current, &mut parts);
    parts
        .into_iter()
        .enumerate()
        .map(|(idx, excerpt)| CitationChunk {
            id: idx + 1,
            source: source.to_string(),
            location: format!("chunk {}", idx + 1),
            excerpt,
        })
        .collect()
}

/// Build a prompt instructing the LLM to answer using ONLY the numbered sources
/// and cite inline as `[1]`, `[2]` with a `References` section.
pub fn build_citation_prompt(question: &str, chunks: &[CitationChunk]) -> String {
    let mut prompt = String::new();
    prompt.push_str(
        "You are a precise research assistant. Answer the user's question using ONLY the numbered sources provided below.\n\
         Rules:\n\
         1. Cite supporting facts inline using bracketed numbers like [1], [2].\n\
         2. Do not invent facts or cite sources not listed below. If the sources do not contain the answer, state that clearly.\n\
         3. End your response with a \"References\" section listing each cited source number, its source path/URL, and location.\n\n",
    );

    prompt.push_str("Sources:\n");
    if chunks.is_empty() {
        prompt.push_str("(No sources provided.)\n");
    } else {
        for chunk in chunks {
            prompt.push_str(&format!(
                "[{}] {} ({})\n{}\n\n",
                chunk.id, chunk.source, chunk.location, chunk.excerpt
            ));
        }
    }

    prompt.push_str("Question:\n");
    prompt.push_str(question.trim());
    prompt.push('\n');
    prompt
}

fn split_words_into_parts(text: &str, max_chars: usize) -> Vec<String> {
    let limit = max_chars.max(1);
    let trimmed = text.trim();
    if trimmed.is_empty() {
        return Vec::new();
    }

    let mut parts = Vec::new();
    let mut current = String::new();
    let mut current_chars: usize = 0;

    for word in trimmed.split_whitespace() {
        let word_chars = word.chars().count();
        let added = if current.is_empty() {
            word_chars
        } else {
            word_chars + 1
        };

        if !current.is_empty() && current_chars + added > limit {
            parts.push(std::mem::take(&mut current));
            current_chars = 0;
        }

        if !current.is_empty() {
            current.push(' ');
            current_chars += 1;
        }
        current.push_str(word);
        current_chars += word_chars;
    }

    if !current.is_empty() {
        parts.push(current);
    }

    parts
}

fn starts_with_tag(slice: &[u8], tag: &[u8]) -> bool {
    if !slice.starts_with(tag) {
        return false;
    }
    match slice.get(tag.len()) {
        None => true,
        Some(b'>' | b'/' | b' ' | b'\t' | b'\n' | b'\r') => true,
        Some(_) => false,
    }
}

fn find_closing_tag(haystack_lower: &str, closing_prefix: &str) -> Option<usize> {
    let mut offset = 0;
    while let Some(pos) = haystack_lower[offset..].find(closing_prefix) {
        let abs = offset + pos;
        let after = abs + closing_prefix.len();
        match haystack_lower.as_bytes().get(after) {
            None | Some(b'>' | b' ' | b'\t' | b'\n' | b'\r') => return Some(abs),
            Some(_) => offset = after,
        }
    }
    None
}

fn decode_basic_entities(input: &str) -> String {
    input
        .replace("&nbsp;", " ")
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&quot;", "\"")
        .replace("&#39;", "'")
        .replace("&apos;", "'")
        .replace("&amp;", "&")
}

fn collapse_whitespace(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    let mut prev_space = true;
    for ch in input.chars() {
        if ch.is_whitespace() {
            if !prev_space {
                out.push(' ');
                prev_space = true;
            }
        } else {
            out.push(ch);
            prev_space = false;
        }
    }
    out.trim_end().to_string()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{SystemTime, UNIX_EPOCH};

    fn temp_file(name: &str, contents: &str) -> std::path::PathBuf {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let path = std::env::temp_dir().join(format!(
            "omegaz-research-{}-{}-{name}",
            std::process::id(),
            nanos
        ));
        fs::write(&path, contents).unwrap();
        path
    }

    #[test]
    fn page_markdown_and_chunks_keep_structure() {
        let html = "<html><head><title>Guide</title></head><body><nav>menu</nav><main><p>First paragraph here.</p><p>Second paragraph, a little longer than the first.</p><ul><li>one</li><li>two</li></ul></main></body></html>";
        let md = page_markdown(html);
        assert!(md.starts_with("# Guide\n\nFirst paragraph here."), "{md}");
        assert!(!md.contains("menu"));

        let chunks = chunk_markdown("https://x.example", &md, 60);
        assert!(chunks.len() >= 2);
        assert_eq!(chunks[0].location, "chunk 1");
        assert!(chunks.iter().all(|c| c.excerpt.chars().count() <= 60));
        let joined: Vec<&str> = chunks.iter().map(|c| c.excerpt.as_str()).collect();
        assert!(
            joined.join("\n").contains("- one\n- two"),
            "lists stay intact"
        );

        let long = "word ".repeat(100);
        let split = chunk_markdown("s", &long, 50);
        assert!(split.len() > 5 && split.iter().all(|c| c.excerpt.chars().count() <= 50));
    }

    #[test]
    fn chunks_local_file_along_line_boundaries_with_locations() {
        let content = "Line 1: alpha\nLine 2: beta\nLine 3: gamma\nLine 4: delta\n";
        let path = temp_file("sample.md", content);

        let chunks = chunk_local_file(&path, 28).unwrap();
        let _ = fs::remove_file(&path);

        assert_eq!(chunks.len(), 2);
        assert_eq!(chunks[0].id, 1);
        assert_eq!(chunks[0].location, "L1-L2");
        assert_eq!(chunks[0].excerpt, "Line 1: alpha\nLine 2: beta");
        assert_eq!(chunks[1].id, 2);
        assert_eq!(chunks[1].location, "L3-L4");
        assert_eq!(chunks[1].excerpt, "Line 3: gamma\nLine 4: delta");
    }

    #[test]
    fn strips_html_tags_scripts_styles_and_collapses_whitespace() {
        let html = r#"
            <!doctype html>
            <html>
              <head>
                <title>Test Page</title>
                <style type="text/css">body { color: red; }</style>
                <script>console.log("secret"); const x = 1 < 2;</script>
              </head>
              <body>
                <!-- hidden comment -->
                <h1>Hello &amp; Welcome</h1>
                <p>First   paragraph.</p>
                <p>Second&nbsp;paragraph &lt;ok&gt;.</p>
              </body>
            </html>
        "#;

        let stripped = strip_html_tags(html);
        assert_eq!(
            stripped,
            "Test Page Hello & Welcome First paragraph. Second paragraph <ok>."
        );
        assert!(!stripped.contains("console.log"));
        assert!(!stripped.contains("color: red"));
        assert!(!stripped.contains("hidden comment"));
    }

    #[test]
    fn builds_citation_prompt_with_numbered_sources_and_references_rule() {
        let chunks = vec![
            CitationChunk {
                id: 1,
                source: "docs/arch.md".to_string(),
                location: "L1-L10".to_string(),
                excerpt: "omegaZ uses SQLite FTS5 for local RAG.".to_string(),
            },
            CitationChunk {
                id: 2,
                source: "https://example.com/spec".to_string(),
                location: "chunk 1".to_string(),
                excerpt: "All SQL queries must be strictly read-only.".to_string(),
            },
        ];

        let prompt = build_citation_prompt("How does omegaZ handle RAG and SQL?", &chunks);
        assert!(prompt.contains("ONLY the numbered sources"));
        assert!(prompt.contains("[1], [2]"));
        assert!(prompt.contains("References"));
        assert!(prompt.contains("[1] docs/arch.md (L1-L10)"));
        assert!(prompt.contains("omegaZ uses SQLite FTS5 for local RAG."));
        assert!(prompt.contains("[2] https://example.com/spec (chunk 1)"));
        assert!(prompt.contains("Question:\nHow does omegaZ handle RAG and SQL?"));
    }

    #[test]
    fn chunks_pdf_file_via_chunk_any_local_file_with_page_1_location() {
        use lopdf::content::{Content, Operation};
        use lopdf::{Document, Object, Stream, dictionary};

        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let path = std::env::temp_dir().join(format!(
            "omegaz-research-pdf-{}-{}.pdf",
            std::process::id(),
            nanos
        ));

        let mut doc = Document::with_version("1.5");
        let pages_id = doc.new_object_id();
        let font_id = doc.add_object(dictionary! {
            "Type" => "Font",
            "Subtype" => "Type1",
            "BaseFont" => "Helvetica",
        });
        let resources_id = doc.add_object(dictionary! {
            "Font" => dictionary! {
                "F1" => font_id,
            },
        });
        let content = Content {
            operations: vec![
                Operation::new("BT", vec![]),
                Operation::new("Tf", vec!["F1".into(), 12.into()]),
                Operation::new("Td", vec![72.into(), 720.into()]),
                Operation::new(
                    "Tj",
                    vec![Object::string_literal("Hello omegaZ PDF research")],
                ),
                Operation::new("ET", vec![]),
            ],
        };
        let content_id = doc.add_object(Stream::new(dictionary! {}, content.encode().unwrap()));
        let page_id = doc.add_object(dictionary! {
            "Type" => "Page",
            "Parent" => pages_id,
            "Contents" => content_id,
            "Resources" => resources_id,
            "MediaBox" => vec![0.into(), 0.into(), 595.into(), 842.into()],
        });
        let pages = dictionary! {
            "Type" => "Pages",
            "Kids" => vec![page_id.into()],
            "Count" => 1,
        };
        doc.objects.insert(pages_id, Object::Dictionary(pages));
        let catalog_id = doc.add_object(dictionary! {
            "Type" => "Catalog",
            "Pages" => pages_id,
        });
        doc.trailer.set("Root", catalog_id);
        doc.save(&path).unwrap();

        let chunks = chunk_any_local_file(&path, 500).expect("should extract PDF chunks");
        let _ = fs::remove_file(&path);

        assert_eq!(chunks.len(), 1);
        assert_eq!(chunks[0].id, 1);
        assert_eq!(chunks[0].location, "page 1");
        assert!(
            chunks[0].excerpt.contains("Hello omegaZ PDF research"),
            "unexpected excerpt: {}",
            chunks[0].excerpt
        );
    }
}
