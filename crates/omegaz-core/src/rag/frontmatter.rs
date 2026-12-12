//! Lightweight YAML-like frontmatter parser/renderer and wikilink extractor.
//!
//! Designed with zero external YAML crates: supports scalar `key: value`,
//! quoted strings, inline `[a, b]` / `["a", "b"]` arrays, and multiline `- item` lists.

use std::collections::HashSet;

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct DocFrontmatter {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub kind: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub scope: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub projects: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub tags: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub sources: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub updated_at: Option<String>,
}

impl DocFrontmatter {
    pub fn is_empty(&self) -> bool {
        self.title.is_none()
            && self.kind.is_none()
            && self.scope.is_none()
            && self.projects.is_empty()
            && self.tags.is_empty()
            && self.sources.is_empty()
            && self.updated_at.is_none()
    }
}

/// Parse a leading `---` ... `---` frontmatter block from `raw`.
///
/// Returns `(DocFrontmatter, body)` where `body` is the remaining slice of `raw`
/// after the closing delimiter line. If no valid leading frontmatter block exists,
/// returns `(DocFrontmatter::default(), raw)`.
pub fn parse_frontmatter(raw: &str) -> (DocFrontmatter, &str) {
    let trimmed_bom = raw.strip_prefix('\u{feff}').unwrap_or(raw);
    let Some(after_open) = strip_opening_delimiter(trimmed_bom) else {
        return (DocFrontmatter::default(), raw);
    };

    // Scan lines until a closing `---` (or `...`) delimiter line.
    let mut offset = 0usize;
    let mut closing_range: Option<(usize, usize)> = None;
    let bytes = after_open.as_bytes();
    while offset <= bytes.len() {
        let line_start = offset;
        let line_end = match after_open[offset..].find('\n') {
            Some(rel) => offset + rel,
            None => bytes.len(),
        };
        let next_offset = if line_end < bytes.len() {
            line_end + 1
        } else {
            bytes.len() + 1
        };
        let line = after_open[line_start..line_end].trim_end_matches('\r');
        let trimmed = line.trim();
        if trimmed == "---" || trimmed == "..." {
            closing_range = Some((line_start, next_offset.min(bytes.len())));
            break;
        }
        offset = next_offset;
    }

    let Some((yaml_end, body_start)) = closing_range else {
        return (DocFrontmatter::default(), raw);
    };

    let yaml_block = &after_open[..yaml_end];
    let body = &after_open[body_start..];
    let fm = parse_yaml_fields(yaml_block);
    (fm, body)
}

fn strip_opening_delimiter(s: &str) -> Option<&str> {
    let first_nl = s.find('\n')?;
    let first_line = s[..first_nl].trim_end_matches('\r');
    if first_line.trim() == "---" {
        Some(&s[first_nl + 1..])
    } else {
        None
    }
}

#[derive(Clone, Copy)]
enum ListField {
    Projects,
    Tags,
    Sources,
}

fn parse_yaml_fields(block: &str) -> DocFrontmatter {
    let mut fm = DocFrontmatter::default();
    let mut active_list: Option<ListField> = None;

    for raw_line in block.lines() {
        let line = raw_line.trim_end_matches('\r');
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') {
            continue;
        }

        if let Some(field) = active_list
            && let Some(item_rest) = trimmed.strip_prefix('-')
            && (item_rest.is_empty() || item_rest.starts_with(char::is_whitespace))
        {
            let item = unquote_scalar(item_rest.trim());
            if !item.is_empty() {
                push_list_item(&mut fm, field, item);
            }
            continue;
        }

        active_list = None;
        let Some((key_raw, val_raw)) = line.split_once(':') else {
            continue;
        };
        let key = key_raw.trim().to_ascii_lowercase();
        let val = val_raw.trim();

        match key.as_str() {
            "title" => {
                let s = unquote_scalar(val);
                if !s.is_empty() {
                    fm.title = Some(s);
                }
            }
            "kind" => {
                let s = unquote_scalar(val);
                if !s.is_empty() {
                    fm.kind = Some(s);
                }
            }
            "scope" => {
                let s = unquote_scalar(val);
                if !s.is_empty() {
                    fm.scope = Some(s);
                }
            }
            "updated_at" => {
                let s = unquote_scalar(val);
                if !s.is_empty() {
                    fm.updated_at = Some(s);
                }
            }
            "projects" => {
                if val.is_empty() {
                    active_list = Some(ListField::Projects);
                } else {
                    for item in parse_list_value(val) {
                        push_list_item(&mut fm, ListField::Projects, item);
                    }
                }
            }
            "tags" => {
                if val.is_empty() {
                    active_list = Some(ListField::Tags);
                } else {
                    for item in parse_list_value(val) {
                        push_list_item(&mut fm, ListField::Tags, item);
                    }
                }
            }
            "sources" => {
                if val.is_empty() {
                    active_list = Some(ListField::Sources);
                } else {
                    for item in parse_list_value(val) {
                        push_list_item(&mut fm, ListField::Sources, item);
                    }
                }
            }
            _ => {}
        }
    }

    fm
}

fn push_list_item(fm: &mut DocFrontmatter, field: ListField, item: String) {
    let target = match field {
        ListField::Projects => &mut fm.projects,
        ListField::Tags => &mut fm.tags,
        ListField::Sources => &mut fm.sources,
    };
    if !target.contains(&item) {
        target.push(item);
    }
}

fn parse_list_value(val: &str) -> Vec<String> {
    let trimmed = val.trim();
    if trimmed.is_empty() {
        return Vec::new();
    }

    if trimmed.starts_with('[') && trimmed.ends_with(']') {
        if let Ok(parsed) = serde_json::from_str::<Vec<String>>(trimmed) {
            return parsed
                .into_iter()
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty())
                .collect();
        }
        let inner = &trimmed[1..trimmed.len() - 1];
        return split_inline_items(inner)
            .into_iter()
            .map(|item| unquote_scalar(item.trim()))
            .filter(|s| !s.is_empty())
            .collect();
    }

    let single = unquote_scalar(trimmed);
    if single.is_empty() {
        Vec::new()
    } else {
        vec![single]
    }
}

fn split_inline_items(inner: &str) -> Vec<String> {
    let mut items = Vec::new();
    let mut current = String::new();
    let mut quote: Option<char> = None;
    let mut escaped = false;

    for ch in inner.chars() {
        if escaped {
            current.push(ch);
            escaped = false;
            continue;
        }
        if let Some(q) = quote {
            current.push(ch);
            if q == '"' && ch == '\\' {
                escaped = true;
            } else if ch == q {
                quote = None;
            }
            continue;
        }
        match ch {
            '"' | '\'' => {
                quote = Some(ch);
                current.push(ch);
            }
            ',' => {
                items.push(std::mem::take(&mut current));
            }
            _ => current.push(ch),
        }
    }
    if !current.trim().is_empty() {
        items.push(current);
    }
    items
}

fn unquote_scalar(val: &str) -> String {
    let trimmed = val.trim();
    if trimmed.len() >= 2 && trimmed.starts_with('"') && trimmed.ends_with('"') {
        if let Ok(decoded) = serde_json::from_str::<String>(trimmed) {
            return decoded;
        }
        return trimmed[1..trimmed.len() - 1].to_string();
    }
    if trimmed.len() >= 2 && trimmed.starts_with('\'') && trimmed.ends_with('\'') {
        return trimmed[1..trimmed.len() - 1].replace("''", "'");
    }
    trimmed.to_string()
}

/// Render `DocFrontmatter` as a clean YAML frontmatter block followed by `body`.
pub fn render_frontmatter(fm: &DocFrontmatter, body: &str) -> String {
    if fm.is_empty() {
        return body.to_string();
    }

    let mut out = String::from("---\n");
    if let Some(title) = fm.title.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
        out.push_str(&format!("title: {}\n", format_yaml_scalar(title)));
    }
    if let Some(kind) = fm.kind.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
        out.push_str(&format!("kind: {}\n", format_yaml_scalar(kind)));
    }
    if let Some(scope) = fm.scope.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
        out.push_str(&format!("scope: {}\n", format_yaml_scalar(scope)));
    }
    if !fm.projects.is_empty() {
        out.push_str(&format!(
            "projects: {}\n",
            serde_json::to_string(&fm.projects).unwrap_or_else(|_| "[]".to_string())
        ));
    }
    if !fm.tags.is_empty() {
        out.push_str(&format!(
            "tags: {}\n",
            serde_json::to_string(&fm.tags).unwrap_or_else(|_| "[]".to_string())
        ));
    }
    if !fm.sources.is_empty() {
        out.push_str(&format!(
            "sources: {}\n",
            serde_json::to_string(&fm.sources).unwrap_or_else(|_| "[]".to_string())
        ));
    }
    if let Some(updated_at) = fm
        .updated_at
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        out.push_str(&format!("updated_at: {}\n", format_yaml_scalar(updated_at)));
    }
    out.push_str("---\n");

    if !body.is_empty() {
        if !body.starts_with('\n') {
            out.push('\n');
        }
        out.push_str(body);
    }
    out
}

fn format_yaml_scalar(s: &str) -> String {
    let needs_quotes = s.is_empty()
        || s.starts_with([
            ' ', '\t', '-', '?', ':', '#', '[', ']', '{', '}', '!', '&', '*', '"', '\'',
        ])
        || s.ends_with([' ', '\t'])
        || s.contains([':', '#', '\n', '\r', '"', '\'']);
    if needs_quotes {
        serde_json::to_string(s).unwrap_or_else(|_| format!("\"{s}\""))
    } else {
        s.to_string()
    }
}

/// Extract unique wikilink targets from `[[Target]]` and `[[Target|Display]]`,
/// preserving first-seen order while ignoring fenced code blocks and inline code.
pub fn extract_wikilinks(body: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut seen = HashSet::new();

    let mut in_fence: Option<(char, usize)> = None;

    for raw_line in body.lines() {
        let line = raw_line.trim_end_matches('\r');
        let trimmed_start = line.trim_start_matches(' ');
        let leading_spaces = line.len() - trimmed_start.len();

        if leading_spaces <= 3 {
            if let Some((fence_ch, fence_len)) = in_fence {
                let count = trimmed_start.chars().take_while(|&c| c == fence_ch).count();
                if count >= fence_len && trimmed_start[count..].trim().is_empty() {
                    in_fence = None;
                }
                continue;
            } else if trimmed_start.starts_with("```") {
                let count = trimmed_start.chars().take_while(|&c| c == '`').count();
                in_fence = Some(('`', count));
                continue;
            } else if trimmed_start.starts_with("~~~") {
                let count = trimmed_start.chars().take_while(|&c| c == '~').count();
                in_fence = Some(('~', count));
                continue;
            }
        }

        if in_fence.is_some() {
            continue;
        }

        extract_wikilinks_from_line(line, &mut out, &mut seen);
    }

    out
}

fn extract_wikilinks_from_line(line: &str, out: &mut Vec<String>, seen: &mut HashSet<String>) {
    let bytes = line.as_bytes();
    let mut i = 0usize;

    while i < bytes.len() {
        // Skip inline code spans (`...` or ``...``)
        if bytes[i] == b'`' {
            let tick_start = i;
            while i < bytes.len() && bytes[i] == b'`' {
                i += 1;
            }
            let tick_count = i - tick_start;
            // Find matching closing sequence of exact tick_count backticks
            let mut found_close = false;
            while i < bytes.len() {
                if bytes[i] == b'`' {
                    let close_start = i;
                    while i < bytes.len() && bytes[i] == b'`' {
                        i += 1;
                    }
                    if i - close_start == tick_count {
                        found_close = true;
                        break;
                    }
                } else {
                    i += 1;
                }
            }
            if !found_close {
                // Unclosed backtick sequence: treat as literal and continue from after opening ticks
                i = tick_start + tick_count;
            }
            continue;
        }

        // Skip escaped `\[[`
        if bytes[i] == b'\\' && i + 1 < bytes.len() {
            i += 2;
            continue;
        }

        if bytes[i] == b'[' && i + 1 < bytes.len() && bytes[i + 1] == b'[' {
            let inner_start = i + 2;
            if let Some(rel_end) = line[inner_start..].find("]]") {
                let raw_inner = &line[inner_start..inner_start + rel_end];
                // Ignore nested brackets or backticks inside malformed links
                if !raw_inner.contains('[') && !raw_inner.contains('\n') {
                    let before_alias = raw_inner.split('|').next().unwrap_or("");
                    let target = before_alias.split('#').next().unwrap_or("").trim();
                    if !target.is_empty() && seen.insert(target.to_string()) {
                        out.push(target.to_string());
                    }
                }
                i = inner_start + rel_end + 2;
                continue;
            }
        }

        i += 1;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_and_render_frontmatter_roundtrip() {
        let raw = "\
---
title: \"SQL Safety: Guide\"
kind: wiki
scope: project:omegaz
projects: [omegaz, \"core-lib\"]
tags:
  - rust
  - sqlite
sources:
  - sources/sql-paper.pdf
updated_at: 2026-12-12T10:00:00Z
---

# SQL Safety

Body text here.
";
        let (fm, body) = parse_frontmatter(raw);
        assert_eq!(fm.title.as_deref(), Some("SQL Safety: Guide"));
        assert_eq!(fm.kind.as_deref(), Some("wiki"));
        assert_eq!(fm.scope.as_deref(), Some("project:omegaz"));
        assert_eq!(fm.projects, vec!["omegaz", "core-lib"]);
        assert_eq!(fm.tags, vec!["rust", "sqlite"]);
        assert_eq!(fm.sources, vec!["sources/sql-paper.pdf"]);
        assert_eq!(fm.updated_at.as_deref(), Some("2026-12-12T10:00:00Z"));
        assert_eq!(body.trim(), "# SQL Safety\n\nBody text here.");

        let rendered = render_frontmatter(&fm, body.trim_start_matches('\n'));
        let (fm2, body2) = parse_frontmatter(&rendered);
        assert_eq!(fm, fm2);
        assert_eq!(body2.trim(), "# SQL Safety\n\nBody text here.");
    }

    #[test]
    fn parse_frontmatter_without_delimiter_returns_default() {
        let raw = "# Just a heading\n\n---\nNot frontmatter.\n";
        let (fm, body) = parse_frontmatter(raw);
        assert_eq!(fm, DocFrontmatter::default());
        assert_eq!(body, raw);
    }

    #[test]
    fn parse_frontmatter_handles_single_quotes_and_inline_arrays() {
        let raw = "---\ntitle: 'It''s a Note'\ntags: ['alpha', beta, \"gamma, delta\"]\n---\nHello";
        let (fm, body) = parse_frontmatter(raw);
        assert_eq!(fm.title.as_deref(), Some("It's a Note"));
        assert_eq!(fm.tags, vec!["alpha", "beta", "gamma, delta"]);
        assert_eq!(body, "Hello");
    }

    #[test]
    fn extract_wikilinks_handles_aliases_dedup_and_code_blocks() {
        let body = "\
See [[Architecture]] and [[SQL Safety|the SQL guide]] and [[Architecture#Layer 1]].
Duplicate [[SQL Safety]] should only appear once.
Inline code `[[IgnoredInline]]` and ``[[AlsoIgnored]]`` must be skipped.
Escaped \\[[EscapedLink]] must be skipped.

```markdown
[[IgnoredFencedBacktick]]
```

~~~
[[IgnoredFencedTilde]]
~~~

After fence: [[คู่มือระบบ|Thai Guide]] and [[notes/subpage.md]].
";
        let links = extract_wikilinks(body);
        assert_eq!(
            links,
            vec!["Architecture", "SQL Safety", "คู่มือระบบ", "notes/subpage.md",]
        );
    }
}
