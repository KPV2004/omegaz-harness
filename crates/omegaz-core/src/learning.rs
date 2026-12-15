use anyhow::{Context, Result, bail};
use serde::{Deserialize, Serialize};
use std::fs;
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LearningNote {
    pub title: String,
    pub tags: Vec<String>,
    pub path: PathBuf,
    pub content: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct LearningProposal {
    pub title: String,
    #[serde(default)]
    pub tags: Vec<String>,
    pub content: String,
}

/// Build a concise prompt instructing an LLM to extract 1-3 reusable facts,
/// decisions, or lessons from a conversation as a strict JSON array.
pub fn build_auto_learn_prompt(messages: &[crate::llm::Message]) -> String {
    let mut prompt = String::from(
        "Extract 1 to 3 reusable facts, decisions, or lessons from the conversation below.\n\
         Return ONLY a valid JSON array with no extra commentary, using this exact schema:\n\
         [{\"title\": \"Short descriptive title\", \"tags\": [\"tag1\", \"tag2\"], \"content\": \"Concise reusable note\"}]\n\
         If there is nothing worth saving, return [].\n\n\
         Conversation:\n",
    );

    for msg in messages {
        let content = msg.content.trim();
        if content.is_empty() {
            continue;
        }
        let role = match msg.role {
            crate::llm::Role::User => "User",
            crate::llm::Role::Assistant => "Assistant",
        };
        prompt.push_str(&format!("{role}: {content}\n"));
    }

    prompt
}

/// Parse a JSON array of `LearningProposal` from raw LLM output, tolerating
/// Markdown code fences (` ```json ... ``` `) and surrounding prose, and
/// skipping entries with empty titles or content.
pub fn parse_learning_proposals(raw: &str) -> Vec<LearningProposal> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Vec::new();
    }

    let parsed = try_parse_proposal_array(trimmed)
        .or_else(|| extract_fenced_json(trimmed).and_then(|s| try_parse_proposal_array(&s)))
        .or_else(|| extract_bracket_slice(trimmed).and_then(try_parse_proposal_array));

    let Some(items) = parsed else {
        return Vec::new();
    };

    items
        .into_iter()
        .filter_map(|item| {
            let title = item.title.trim().to_string();
            let content = item.content.trim().to_string();
            if title.is_empty() || content.is_empty() {
                return None;
            }
            let tags = item
                .tags
                .into_iter()
                .map(|t| t.trim().to_string())
                .filter(|t| !t.is_empty())
                .collect();
            Some(LearningProposal {
                title,
                tags,
                content,
            })
        })
        .collect()
}

fn try_parse_proposal_array(candidate: &str) -> Option<Vec<LearningProposal>> {
    serde_json::from_str::<Vec<LearningProposal>>(candidate.trim()).ok()
}

fn extract_fenced_json(raw: &str) -> Option<String> {
    let mut rest = raw;
    while let Some(start) = rest.find("```") {
        let after_open = &rest[start + 3..];
        let body_start = after_open.find('\n')? + 1;
        let body_and_tail = &after_open[body_start..];
        let end = body_and_tail.find("```")?;
        let candidate = body_and_tail[..end].trim();
        if !candidate.is_empty() && try_parse_proposal_array(candidate).is_some() {
            return Some(candidate.to_string());
        }
        rest = &body_and_tail[end + 3..];
    }
    None
}

fn extract_bracket_slice(raw: &str) -> Option<&str> {
    let start = raw.find('[')?;
    let end = raw.rfind(']')?;
    if end > start {
        Some(&raw[start..=end])
    } else {
        None
    }
}

/// Convert an arbitrary title into a filesystem-safe ASCII slug.
pub fn slugify(title: &str) -> String {
    let mut slug = String::new();
    let mut prev_dash = false;

    for ch in title.chars() {
        if ch.is_ascii_alphanumeric() {
            slug.push(ch.to_ascii_lowercase());
            prev_dash = false;
        } else if !prev_dash && !slug.is_empty() {
            slug.push('-');
            prev_dash = true;
        }
    }

    let trimmed = slug.trim_matches('-').to_string();
    if trimmed.is_empty() {
        "note".to_string()
    } else {
        trimmed
    }
}

/// Save a learning note as a Markdown file with YAML frontmatter in `knowledge_dir`.
/// Creates `knowledge_dir` if it does not exist and avoids overwriting existing files
/// by appending `-2`, `-3`, ... to the slug.
pub fn save_learning_note(
    knowledge_dir: &Path,
    title: &str,
    tags: &[String],
    content: &str,
) -> Result<PathBuf> {
    let clean_title = title.trim();
    if clean_title.is_empty() {
        bail!("Learning note title cannot be empty");
    }

    fs::create_dir_all(knowledge_dir).with_context(|| {
        format!(
            "Failed to create knowledge directory: {}",
            knowledge_dir.display()
        )
    })?;

    let base_slug = slugify(clean_title);
    let mut candidate = knowledge_dir.join(format!("{base_slug}.md"));
    let mut counter: usize = 2;
    while candidate.exists() {
        candidate = knowledge_dir.join(format!("{base_slug}-{counter}.md"));
        counter += 1;
    }

    let serialized_title = serde_json::to_string(clean_title)?;
    let serialized_tags: Vec<String> = tags
        .iter()
        .map(|t| t.trim())
        .filter(|t| !t.is_empty())
        .map(serde_json::to_string)
        .collect::<std::result::Result<Vec<_>, _>>()?;

    let frontmatter = format!(
        "---\ntitle: {serialized_title}\ntags: [{}]\nsource: \"/learn\"\n---\n\n",
        serialized_tags.join(", ")
    );

    let mut body = String::with_capacity(frontmatter.len() + content.len() + 1);
    body.push_str(&frontmatter);
    body.push_str(content.trim_end());
    body.push('\n');

    fs::write(&candidate, body)
        .with_context(|| format!("Failed to write learning note: {}", candidate.display()))?;

    Ok(candidate)
}

/// Return a sorted list of `.md` files directly inside `knowledge_dir`.
pub fn list_learning_notes(knowledge_dir: &Path) -> Result<Vec<PathBuf>> {
    if !knowledge_dir.exists() {
        return Ok(Vec::new());
    }

    let mut notes = Vec::new();
    for entry in fs::read_dir(knowledge_dir).with_context(|| {
        format!(
            "Failed to read knowledge directory: {}",
            knowledge_dir.display()
        )
    })? {
        let entry = entry?;
        let path = entry.path();
        if path.is_file()
            && path
                .extension()
                .and_then(|ext| ext.to_str())
                .is_some_and(|ext| ext.eq_ignore_ascii_case("md"))
        {
            notes.push(path);
        }
    }

    notes.sort();
    Ok(notes)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{SystemTime, UNIX_EPOCH};

    fn make_temp_dir(label: &str) -> PathBuf {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let dir = std::env::temp_dir().join(format!(
            "omegaz-learning-{label}-{}-{nanos}",
            std::process::id()
        ));
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn slugify_handles_spaces_punctuation_and_non_ascii() {
        assert_eq!(slugify("Rust Async Patterns!"), "rust-async-patterns");
        assert_eq!(slugify("  Hello---World__2025  "), "hello-world-2025");
        assert_eq!(slugify("บันทึกการเรียนรู้"), "note");
        assert_eq!(slugify("   "), "note");
    }

    #[test]
    fn save_and_list_learning_notes_handles_collisions() {
        let dir = make_temp_dir("collisions");
        let nested = dir.join("knowledge");

        let tags = vec!["rust".to_string(), "sql".to_string()];
        let first =
            save_learning_note(&nested, "Postgres Tuning", &tags, "Use EXPLAIN ANALYZE.").unwrap();
        let second = save_learning_note(
            &nested,
            "Postgres Tuning",
            &tags,
            "Check index selectivity.",
        )
        .unwrap();
        let third =
            save_learning_note(&nested, "Postgres Tuning", &[], "Vacuum regularly.").unwrap();

        assert_eq!(first.file_name().unwrap(), "postgres-tuning.md");
        assert_eq!(second.file_name().unwrap(), "postgres-tuning-2.md");
        assert_eq!(third.file_name().unwrap(), "postgres-tuning-3.md");

        let first_text = fs::read_to_string(&first).unwrap();
        assert!(first_text.contains("title: \"Postgres Tuning\""));
        assert!(first_text.contains("tags: [\"rust\", \"sql\"]"));
        assert!(first_text.contains("source: \"/learn\""));
        assert!(first_text.contains("Use EXPLAIN ANALYZE."));

        // Non-.md files should be ignored by list_learning_notes.
        fs::write(nested.join("ignore.txt"), "not markdown").unwrap();

        let listed = list_learning_notes(&nested).unwrap();
        assert_eq!(listed.len(), 3);
        assert_eq!(
            listed,
            vec![second, third, first].into_iter().sorted_paths()
        );

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn build_auto_learn_prompt_includes_schema_and_messages() {
        let messages = vec![
            crate::llm::Message {
                images: Vec::new(),
                role: crate::llm::Role::User,
                content: "How do we avoid duplicate FTS5 rows?".to_string(),
            },
            crate::llm::Message {
                images: Vec::new(),
                role: crate::llm::Role::Assistant,
                content: "Delete by path before inserting into docs_fts.".to_string(),
            },
        ];

        let prompt = build_auto_learn_prompt(&messages);
        assert!(prompt.contains("1 to 3"));
        assert!(prompt.contains("JSON array"));
        assert!(prompt.contains("User: How do we avoid duplicate FTS5 rows?"));
        assert!(prompt.contains("Assistant: Delete by path before inserting into docs_fts."));
    }

    #[test]
    fn parse_learning_proposals_handles_plain_fenced_prose_and_invalid() {
        // Plain JSON with empty entry that should be skipped
        let plain = r#"[
            {"title": "FTS5 Dedup", "tags": ["sqlite", " rag ", ""], "content": "Delete by path first."},
            {"title": "   ", "tags": ["empty"], "content": "Should be skipped"},
            {"title": "No Content", "tags": [], "content": "   "}
        ]"#;
        let parsed_plain = parse_learning_proposals(plain);
        assert_eq!(
            parsed_plain,
            vec![LearningProposal {
                title: "FTS5 Dedup".to_string(),
                tags: vec!["sqlite".to_string(), "rag".to_string()],
                content: "Delete by path first.".to_string(),
            }]
        );

        // Fenced JSON wrapped in prose
        let fenced = "Here are the extracted learnings:\n```json\n[\n  {\"title\": \"Hybrid RRF\", \"tags\": [\"rag\", \"ollama\"], \"content\": \"Use k=60 for reciprocal rank fusion.\"}\n]\n```\nHope this helps!";
        let parsed_fenced = parse_learning_proposals(fenced);
        assert_eq!(
            parsed_fenced,
            vec![LearningProposal {
                title: "Hybrid RRF".to_string(),
                tags: vec!["rag".to_string(), "ollama".to_string()],
                content: "Use k=60 for reciprocal rank fusion.".to_string(),
            }]
        );

        // Unfenced JSON with surrounding prose
        let prose = "Sure! [{\"title\": \"Offline Fallback\", \"content\": \"Fall back to BM25 when Ollama is offline.\"}] Done.";
        let parsed_prose = parse_learning_proposals(prose);
        assert_eq!(
            parsed_prose,
            vec![LearningProposal {
                title: "Offline Fallback".to_string(),
                tags: Vec::new(),
                content: "Fall back to BM25 when Ollama is offline.".to_string(),
            }]
        );

        // Invalid text
        assert!(parse_learning_proposals("not json at all").is_empty());
        assert!(parse_learning_proposals("").is_empty());
        assert!(parse_learning_proposals("```json\n{bad}\n```").is_empty());
    }

    trait SortPaths {
        fn sorted_paths(self) -> Vec<PathBuf>;
    }

    impl<I: Iterator<Item = PathBuf>> SortPaths for I {
        fn sorted_paths(self) -> Vec<PathBuf> {
            let mut v: Vec<PathBuf> = self.collect();
            v.sort();
            v
        }
    }
}
