use std::fs;
use std::path::Path;
use std::time::{SystemTime, UNIX_EPOCH};

use anyhow::{Context, Result, bail};
use rusqlite::{Connection, params};
use serde::{Deserialize, Serialize};

use crate::llm::{Message, Role};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SessionSummary {
    pub id: String,
    pub profile: String,
    pub title: String,
    pub message_count: usize,
}

pub struct SessionStore {
    conn: Connection,
}

impl SessionStore {
    pub fn open(db_path: &Path) -> Result<Self> {
        if let Some(parent) = db_path.parent()
            && !parent.as_os_str().is_empty()
        {
            fs::create_dir_all(parent)
                .with_context(|| format!("failed to create directory {}", parent.display()))?;
        }

        let conn = Connection::open(db_path)
            .with_context(|| format!("failed to open sessions db at {}", db_path.display()))?;

        conn.execute_batch(
            "CREATE TABLE IF NOT EXISTS sessions (
                id TEXT PRIMARY KEY,
                profile TEXT NOT NULL,
                title TEXT NOT NULL,
                created_at INTEGER NOT NULL
            );
            CREATE TABLE IF NOT EXISTS messages (
                id INTEGER PRIMARY KEY AUTOINCREMENT,
                session_id TEXT NOT NULL,
                role TEXT NOT NULL,
                content TEXT NOT NULL,
                created_at INTEGER NOT NULL
            );
            CREATE INDEX IF NOT EXISTS idx_messages_session_id ON messages(session_id);",
        )
        .context("failed to initialize session tables")?;

        // Older databases have no attachments column; add it once in place.
        let has_attachments = {
            let mut stmt = conn
                .prepare("PRAGMA table_info(messages)")
                .context("failed to inspect messages table")?;
            let rows = stmt
                .query_map([], |row| row.get::<_, String>(1))
                .context("failed to read messages columns")?;
            let mut found = false;
            for name in rows.flatten() {
                if name == "attachments" {
                    found = true;
                    break;
                }
            }
            found
        };
        if !has_attachments {
            conn.execute(
                "ALTER TABLE messages ADD COLUMN attachments TEXT NOT NULL DEFAULT '[]'",
                [],
            )
            .context("failed to add attachments column to messages")?;
        }

        Ok(Self { conn })
    }

    pub fn create_session(&self, id: &str, profile: &str, title: &str) -> Result<()> {
        let now = unix_timestamp_secs();
        self.conn
            .execute(
                "INSERT INTO sessions (id, profile, title, created_at) VALUES (?1, ?2, ?3, ?4)",
                params![id, profile, title, now],
            )
            .with_context(|| format!("failed to create session '{id}'"))?;
        Ok(())
    }

    pub fn append_message(&self, session_id: &str, role: Role, content: &str) -> Result<()> {
        self.append_message_with_attachments(session_id, role, content, "[]")
    }

    pub fn append_message_with_attachments(
        &self,
        session_id: &str,
        role: Role,
        content: &str,
        attachments_json: &str,
    ) -> Result<()> {
        let now = unix_timestamp_secs();
        let role_str = match role {
            Role::User => "user",
            Role::Assistant => "assistant",
        };
        self.conn
            .execute(
                "INSERT INTO messages (session_id, role, content, attachments, created_at) VALUES (?1, ?2, ?3, ?4, ?5)",
                params![session_id, role_str, content, attachments_json, now],
            )
            .with_context(|| format!("failed to append message to session '{session_id}'"))?;
        Ok(())
    }

    pub fn list_sessions(&self, profile: &str) -> Result<Vec<SessionSummary>> {
        let mut stmt = self
            .conn
            .prepare(
                "SELECT s.id, s.profile, s.title, COUNT(m.id) \
                 FROM sessions s \
                 LEFT JOIN messages m ON m.session_id = s.id \
                 WHERE s.profile = ?1 \
                 GROUP BY s.id \
                 ORDER BY s.created_at DESC, s.rowid DESC",
            )
            .context("failed to prepare list_sessions query")?;

        collect_session_summaries(&mut stmt, params![profile])
    }

    pub fn rename_session(&self, session_id: &str, new_title: &str) -> Result<()> {
        let trimmed = new_title.trim();
        if trimmed.is_empty() {
            bail!("session title cannot be empty");
        }
        self.conn
            .execute(
                "UPDATE sessions SET title = ?1 WHERE id = ?2",
                params![trimmed, session_id],
            )
            .with_context(|| format!("failed to rename session '{session_id}'"))?;
        Ok(())
    }

    pub fn delete_session(&self, session_id: &str) -> Result<bool> {
        self.conn
            .execute(
                "DELETE FROM messages WHERE session_id = ?1",
                params![session_id],
            )
            .with_context(|| format!("failed to delete messages for session '{session_id}'"))?;
        let deleted = self
            .conn
            .execute("DELETE FROM sessions WHERE id = ?1", params![session_id])
            .with_context(|| format!("failed to delete session '{session_id}'"))?;
        Ok(deleted > 0)
    }

    pub fn search_sessions(&self, profile: &str, query: &str) -> Result<Vec<SessionSummary>> {
        let trimmed = query.trim();
        if trimmed.is_empty() {
            return self.list_sessions(profile);
        }

        let mut stmt = self
            .conn
            .prepare(
                "SELECT s.id, s.profile, s.title, COUNT(m.id) \
                 FROM sessions s \
                 LEFT JOIN messages m ON m.session_id = s.id \
                 WHERE s.profile = ?1 \
                   AND (s.title LIKE '%' || ?2 || '%' \
                        OR EXISTS (SELECT 1 FROM messages m2 WHERE m2.session_id = s.id AND m2.content LIKE '%' || ?2 || '%')) \
                 GROUP BY s.id \
                 ORDER BY s.created_at DESC, s.rowid DESC",
            )
            .context("failed to prepare search_sessions query")?;

        collect_session_summaries(&mut stmt, params![profile, trimmed])
    }

    pub fn export_session_markdown(&self, session_id: &str) -> Result<(String, String)> {
        let (title, _created_at): (String, i64) = self
            .conn
            .query_row(
                "SELECT title, created_at FROM sessions WHERE id = ?1",
                params![session_id],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .with_context(|| format!("failed to fetch session '{session_id}'"))?;

        let messages = self.load_messages_with_attachments(session_id)?;
        let mut markdown = format!("# {title}\n\n> Exported from omegaZ (Ωz)\n\n---\n");
        for msg in messages {
            let speaker = match msg.role {
                Role::User => "User",
                Role::Assistant => "omegaZ",
            };
            markdown.push_str(&format!("\n### {speaker}\n{}\n", msg.content));
            if let Ok(items) = serde_json::from_str::<Vec<serde_json::Value>>(&msg.attachments_json)
                && !items.is_empty()
            {
                let names: Vec<String> = items
                    .iter()
                    .filter_map(|item| item.get("name").and_then(|v| v.as_str()))
                    .map(ToString::to_string)
                    .collect();
                if !names.is_empty() {
                    markdown.push_str(&format!("\nAttachments: {}\n", names.join(", ")));
                }
            }
        }
        Ok((title, markdown))
    }

    pub fn load_messages(&self, session_id: &str) -> Result<Vec<Message>> {
        Ok(self
            .load_messages_with_attachments(session_id)?
            .into_iter()
            .map(|m| Message::text(m.role, m.content))
            .collect())
    }

    pub fn load_messages_with_attachments(&self, session_id: &str) -> Result<Vec<StoredMessage>> {
        let mut stmt = self
            .conn
            .prepare(
                "SELECT role, content, attachments \
                 FROM messages \
                 WHERE session_id = ?1 \
                 ORDER BY id ASC",
            )
            .context("failed to prepare load_messages query")?;

        let rows = stmt
            .query_map(params![session_id], |row| {
                let role: String = row.get(0)?;
                let content: String = row.get(1)?;
                let attachments_json: String = row.get(2)?;
                Ok((role, content, attachments_json))
            })
            .context("failed to execute load_messages query")?;

        let mut messages = Vec::new();
        for row in rows {
            let (role_str, content, attachments_json) =
                row.context("failed to decode message row")?;
            let role = match role_str.as_str() {
                "user" => Role::User,
                "assistant" => Role::Assistant,
                other => bail!("unknown message role in database: '{other}'"),
            };
            messages.push(StoredMessage {
                role,
                content,
                attachments_json,
            });
        }
        Ok(messages)
    }
}

/// A stored message with its serialized attachment metadata (opaque to core).
#[derive(Debug, Clone)]
pub struct StoredMessage {
    pub role: Role,
    pub content: String,
    pub attachments_json: String,
}

fn collect_session_summaries<P: rusqlite::Params>(
    stmt: &mut rusqlite::Statement<'_>,
    params: P,
) -> Result<Vec<SessionSummary>> {
    let rows = stmt
        .query_map(params, |row| {
            let count: i64 = row.get(3)?;
            Ok(SessionSummary {
                id: row.get(0)?,
                profile: row.get(1)?,
                title: row.get(2)?,
                message_count: usize::try_from(count).unwrap_or(0),
            })
        })
        .context("failed to execute session summary query")?;

    let mut sessions = Vec::new();
    for row in rows {
        sessions.push(row.context("failed to decode SessionSummary row")?);
    }
    Ok(sessions)
}

fn unix_timestamp_secs() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| i64::try_from(d.as_secs()).unwrap_or(i64::MAX))
        .unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;
    use std::sync::atomic::{AtomicU64, Ordering};

    static TEST_COUNTER: AtomicU64 = AtomicU64::new(0);

    fn make_temp_db(label: &str) -> (PathBuf, PathBuf) {
        let id = TEST_COUNTER.fetch_add(1, Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!(
            "omegaz_sessions_test_{}_{}_{}",
            label,
            std::process::id(),
            id
        ));
        let _ = fs::remove_dir_all(&dir);
        let db_path = dir.join("sessions.sqlite");
        (dir, db_path)
    }

    #[test]
    fn session_and_messages_round_trip() {
        let (dir, db_path) = make_temp_db("round_trip");
        let store = SessionStore::open(&db_path).unwrap();

        store
            .create_session("sess-1", "default", "First Chat")
            .unwrap();
        store.create_session("sess-2", "work", "Work Chat").unwrap();

        store
            .append_message("sess-1", Role::User, "Hello, harness!")
            .unwrap();
        store
            .append_message("sess-1", Role::Assistant, "Hi! How can I help?")
            .unwrap();

        let default_sessions = store.list_sessions("default").unwrap();
        assert_eq!(default_sessions.len(), 1);
        assert_eq!(default_sessions[0].id, "sess-1");
        assert_eq!(default_sessions[0].profile, "default");
        assert_eq!(default_sessions[0].title, "First Chat");
        assert_eq!(default_sessions[0].message_count, 2);

        let work_sessions = store.list_sessions("work").unwrap();
        assert_eq!(work_sessions.len(), 1);
        assert_eq!(work_sessions[0].id, "sess-2");
        assert_eq!(work_sessions[0].message_count, 0);

        let messages = store.load_messages("sess-1").unwrap();
        assert_eq!(messages.len(), 2);
        assert_eq!(messages[0].role, Role::User);
        assert_eq!(messages[0].content, "Hello, harness!");
        assert_eq!(messages[1].role, Role::Assistant);
        assert_eq!(messages[1].content, "Hi! How can I help?");

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn rename_and_delete_session() {
        let (dir, db_path) = make_temp_db("rename_delete");
        let store = SessionStore::open(&db_path).unwrap();

        store
            .create_session("sess-1", "default", "Initial Title")
            .unwrap();
        store.append_message("sess-1", Role::User, "Hello").unwrap();

        assert!(store.rename_session("sess-1", "   ").is_err());
        store.rename_session("sess-1", "  Renamed Chat  ").unwrap();

        let sessions = store.list_sessions("default").unwrap();
        assert_eq!(sessions.len(), 1);
        assert_eq!(sessions[0].title, "Renamed Chat");

        assert!(store.delete_session("sess-1").unwrap());
        assert!(!store.delete_session("sess-1").unwrap());
        assert!(store.list_sessions("default").unwrap().is_empty());
        assert!(store.load_messages("sess-1").unwrap().is_empty());

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn search_sessions_matches_title_and_content() {
        let (dir, db_path) = make_temp_db("search");
        let store = SessionStore::open(&db_path).unwrap();

        store
            .create_session("sess-1", "default", "Rust Debugging")
            .unwrap();
        store
            .append_message("sess-1", Role::User, "Borrow checker question")
            .unwrap();
        store
            .append_message("sess-1", Role::Assistant, "Try using a reference.")
            .unwrap();

        store
            .create_session("sess-2", "default", "General Notes")
            .unwrap();
        store
            .append_message("sess-2", Role::User, "Need help with SQLite queries")
            .unwrap();

        store
            .create_session("sess-3", "other", "Rust Other Profile")
            .unwrap();

        let all = store.search_sessions("default", "   ").unwrap();
        assert_eq!(all.len(), 2);

        let by_title = store.search_sessions("default", "rust").unwrap();
        assert_eq!(by_title.len(), 1);
        assert_eq!(by_title[0].id, "sess-1");
        assert_eq!(by_title[0].message_count, 2);

        let by_content = store.search_sessions("default", "sqlite").unwrap();
        assert_eq!(by_content.len(), 1);
        assert_eq!(by_content[0].id, "sess-2");
        assert_eq!(by_content[0].message_count, 1);

        let none = store.search_sessions("default", "nonexistent").unwrap();
        assert!(none.is_empty());

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn attachments_round_trip_and_export_names() {
        let (dir, db_path) = make_temp_db("attachments");
        let store = SessionStore::open(&db_path).unwrap();
        store
            .create_session("sess-att", "personal", "With files")
            .unwrap();
        let json = r#"[{"id":"id1","name":"notes.md","path":"/tmp/notes.md","mime":"text/markdown","kind":"file","size":12}]"#;
        store
            .append_message_with_attachments("sess-att", Role::User, "Check this", json)
            .unwrap();
        let rows = store.load_messages_with_attachments("sess-att").unwrap();
        assert_eq!(rows[0].attachments_json, json);
        let (_, markdown) = store.export_session_markdown("sess-att").unwrap();
        assert!(markdown.contains("Attachments: notes.md"), "{markdown}");
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn export_session_markdown_formats_conversation() {
        let (dir, db_path) = make_temp_db("export_md");
        let store = SessionStore::open(&db_path).unwrap();

        store
            .create_session("sess-1", "default", "Architecture Review")
            .unwrap();
        store
            .append_message("sess-1", Role::User, "How does SessionStore work?")
            .unwrap();
        store
            .append_message("sess-1", Role::Assistant, "It uses SQLite.")
            .unwrap();

        let (title, markdown) = store.export_session_markdown("sess-1").unwrap();
        assert_eq!(title, "Architecture Review");
        assert_eq!(
            markdown,
            "# Architecture Review\n\n> Exported from omegaZ (Ωz)\n\n---\n\n### User\nHow does SessionStore work?\n\n### omegaZ\nIt uses SQLite.\n"
        );
        assert!(store.export_session_markdown("missing").is_err());

        let _ = fs::remove_dir_all(&dir);
    }
}
