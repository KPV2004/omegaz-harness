use anyhow::Result;
use ignore::WalkBuilder;
use serde::{Deserialize, Serialize};
use similar::TextDiff;
use std::fs;
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SearchMatch {
    pub path: PathBuf,
    pub line_number: usize,
    pub line: String,
}

/// Search UTF-8 text files under `root` for case-insensitive substring matches of `query`,
/// respecting `.gitignore` rules and capping results at `max_results`.
pub fn search_repo(root: &Path, query: &str, max_results: usize) -> Result<Vec<SearchMatch>> {
    if query.is_empty() || max_results == 0 {
        return Ok(Vec::new());
    }

    let needle = query.to_lowercase();
    let mut matches = Vec::new();

    let walker = WalkBuilder::new(root)
        .hidden(false)
        .git_ignore(true)
        .git_global(true)
        .git_exclude(true)
        .filter_entry(|entry| entry.file_name() != ".git")
        .build();

    for entry in walker {
        let Ok(entry) = entry else {
            continue;
        };

        let path = entry.path();
        if !path.is_file() {
            continue;
        }

        let Ok(bytes) = fs::read(path) else {
            continue;
        };

        // Skip binary files (NUL byte heuristic) and non-UTF-8 files gracefully.
        if bytes.contains(&0) {
            continue;
        }
        let Ok(text) = std::str::from_utf8(&bytes) else {
            continue;
        };

        for (idx, line) in text.lines().enumerate() {
            if line.to_lowercase().contains(&needle) {
                let rel_path = path
                    .strip_prefix(root)
                    .map(Path::to_path_buf)
                    .unwrap_or_else(|_| path.to_path_buf());
                matches.push(SearchMatch {
                    path: rel_path,
                    line_number: idx + 1,
                    line: line.to_string(),
                });

                if matches.len() >= max_results {
                    return Ok(matches);
                }
            }
        }
    }

    Ok(matches)
}

/// Generate a unified diff between `old_text` and `new_text` with `--- a/<path_label>`
/// and `+++ b/<path_label>` headers.
pub fn preview_diff(old_text: &str, new_text: &str, path_label: &str) -> String {
    let diff = TextDiff::from_lines(old_text, new_text);
    diff.unified_diff()
        .context_radius(3)
        .header(&format!("a/{path_label}"), &format!("b/{path_label}"))
        .to_string()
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
            "omegaz-coding-{label}-{}-{nanos}",
            std::process::id()
        ));
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn search_repo_finds_case_insensitive_matches_and_respects_gitignore() {
        let dir = make_temp_dir("search");
        // Initialize a minimal .git directory so `ignore` honors `.gitignore`.
        fs::create_dir_all(dir.join(".git")).unwrap();
        fs::write(dir.join(".gitignore"), "ignored.txt\n").unwrap();

        fs::write(
            dir.join("hello.rs"),
            "fn main() {\n    println!(\"Hello OmegaZ\");\n}\n",
        )
        .unwrap();
        fs::write(dir.join("ignored.txt"), "Hello OmegaZ ignored\n").unwrap();
        fs::write(
            dir.join("binary.bin"),
            [0u8, 1, 2, b'O', b'm', b'e', b'g', b'a'],
        )
        .unwrap();

        let matches = search_repo(&dir, "omegaz", 10).unwrap();
        assert_eq!(matches.len(), 1);
        assert_eq!(matches[0].path, PathBuf::from("hello.rs"));
        assert_eq!(matches[0].line_number, 2);
        assert!(matches[0].line.contains("Hello OmegaZ"));

        // Verify max_results cap.
        fs::write(dir.join("many.txt"), "match 1\nmatch 2\nmatch 3\n").unwrap();
        let capped = search_repo(&dir, "match", 2).unwrap();
        assert_eq!(capped.len(), 2);

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn preview_diff_produces_unified_headers_and_changes() {
        let old_text = "line 1\nline 2\nline 3\n";
        let new_text = "line 1\nline TWO\nline 3\n";
        let diff = preview_diff(old_text, new_text, "src/main.rs");

        assert!(diff.contains("--- a/src/main.rs"));
        assert!(diff.contains("+++ b/src/main.rs"));
        assert!(diff.contains("-line 2"));
        assert!(diff.contains("+line TWO"));
    }
}
