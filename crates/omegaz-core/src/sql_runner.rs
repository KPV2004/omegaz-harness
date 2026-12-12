use anyhow::{Context, Result};
use rusqlite::{Connection, OpenFlags, types::ValueRef};
use serde::{Deserialize, Serialize};
use std::path::Path;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct QueryResult {
    pub columns: Vec<String>,
    pub rows: Vec<Vec<String>>,
    pub row_count: usize,
    pub truncated: bool,
}

/// Execute a read-only SQL query against a SQLite database with defense-in-depth:
/// 1. Validates the SQL AST via `sql_guard::validate_read_only_sql` before opening the DB.
/// 2. Opens SQLite with `SQLITE_OPEN_READ_ONLY | SQLITE_OPEN_NO_MUTEX`.
/// 3. Caps returned rows at `max_rows`, setting `truncated = true` if additional rows exist.
pub fn run_read_only_sqlite(db_path: &Path, sql: &str, max_rows: usize) -> Result<QueryResult> {
    // Layer 1: AST-level read-only validation before touching the database.
    crate::sql_guard::validate_read_only_sql(sql)?;

    // Layer 2: Database-level read-only connection flags.
    let conn = open_read_only(db_path)?;

    let mut stmt = conn
        .prepare(sql)
        .with_context(|| format!("Failed to prepare SQL query on {}", db_path.display()))?;

    let columns: Vec<String> = stmt.column_names().into_iter().map(String::from).collect();
    let col_count = columns.len();

    let mut query_rows = stmt
        .query([])
        .with_context(|| format!("Failed to execute SQL query on {}", db_path.display()))?;

    let mut rows = Vec::new();
    let mut truncated = false;

    while let Some(row) = query_rows.next()? {
        if rows.len() >= max_rows {
            truncated = true;
            break;
        }

        let mut values = Vec::with_capacity(col_count);
        for idx in 0..col_count {
            let value = row.get_ref(idx)?;
            values.push(format_sqlite_value(value));
        }
        rows.push(values);
    }

    let row_count = rows.len();
    Ok(QueryResult {
        columns,
        rows,
        row_count,
        truncated,
    })
}

/// Open a SQLite database in read-only mode and return all `CREATE TABLE` and
/// `CREATE VIEW` DDL statements from `sqlite_master` formatted cleanly for Layer-1 CAG injection.
pub fn introspect_sqlite_schema(db_path: &Path) -> Result<String> {
    let conn = open_read_only(db_path)?;

    let mut stmt = conn.prepare(
        "SELECT sql FROM sqlite_master \
         WHERE type IN ('table', 'view') \
           AND sql IS NOT NULL \
           AND name NOT LIKE 'sqlite_%' \
         ORDER BY CASE type WHEN 'table' THEN 0 ELSE 1 END, name ASC",
    )?;

    let mut ddl_statements = Vec::new();
    let mut rows = stmt.query([])?;
    while let Some(row) = rows.next()? {
        let ddl: String = row.get(0)?;
        let trimmed = ddl.trim();
        if !trimmed.is_empty() {
            if trimmed.ends_with(';') {
                ddl_statements.push(trimmed.to_string());
            } else {
                ddl_statements.push(format!("{trimmed};"));
            }
        }
    }

    Ok(ddl_statements.join("\n\n"))
}

fn open_read_only(db_path: &Path) -> Result<Connection> {
    Connection::open_with_flags(
        db_path,
        OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX,
    )
    .with_context(|| {
        format!(
            "Failed to open SQLite database in read-only mode: {}",
            db_path.display()
        )
    })
}

fn format_sqlite_value(value: ValueRef<'_>) -> String {
    match value {
        ValueRef::Null => "NULL".to_string(),
        ValueRef::Integer(i) => i.to_string(),
        ValueRef::Real(f) => f.to_string(),
        ValueRef::Text(bytes) => String::from_utf8_lossy(bytes).into_owned(),
        ValueRef::Blob(bytes) => format!("<BLOB {} bytes>", bytes.len()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use std::path::PathBuf;
    use std::time::{SystemTime, UNIX_EPOCH};

    fn create_sample_db() -> PathBuf {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let path = std::env::temp_dir().join(format!(
            "omegaz-sql-runner-{}-{}.db",
            std::process::id(),
            nanos
        ));

        let conn = Connection::open(&path).unwrap();
        conn.execute_batch(
            "CREATE TABLE users (
                 id INTEGER PRIMARY KEY,
                 name TEXT NOT NULL,
                 score REAL,
                 bio TEXT,
                 avatar BLOB
             );
             CREATE VIEW active_users AS SELECT id, name FROM users WHERE score > 0;
             INSERT INTO users (id, name, score, bio, avatar) VALUES
                 (1, 'Alice', 95.5, 'Engineer', X'DEADBEEF'),
                 (2, 'Bob', 80.0, NULL, NULL),
                 (3, 'Charlie', 70.25, 'Analyst', NULL);",
        )
        .unwrap();

        path
    }

    #[test]
    fn select_returns_exact_columns_rows_and_truncates_at_max_rows() {
        let db_path = create_sample_db();

        let result = run_read_only_sqlite(
            &db_path,
            "SELECT id, name, score, bio, avatar FROM users ORDER BY id ASC",
            2,
        )
        .unwrap();

        assert_eq!(result.columns, vec!["id", "name", "score", "bio", "avatar"]);
        assert_eq!(result.row_count, 2);
        assert!(result.truncated);
        assert_eq!(
            result.rows,
            vec![
                vec![
                    "1".to_string(),
                    "Alice".to_string(),
                    "95.5".to_string(),
                    "Engineer".to_string(),
                    "<BLOB 4 bytes>".to_string(),
                ],
                vec![
                    "2".to_string(),
                    "Bob".to_string(),
                    "80".to_string(),
                    "NULL".to_string(),
                    "NULL".to_string(),
                ],
            ]
        );

        let all =
            run_read_only_sqlite(&db_path, "SELECT id, name FROM users ORDER BY id", 10).unwrap();
        assert_eq!(all.row_count, 3);
        assert!(!all.truncated);

        let _ = fs::remove_file(&db_path);
    }

    #[test]
    fn introspect_sqlite_schema_returns_table_and_view_ddl() {
        let db_path = create_sample_db();

        let schema = introspect_sqlite_schema(&db_path).unwrap();
        let _ = fs::remove_file(&db_path);

        assert!(schema.contains("CREATE TABLE users"));
        assert!(schema.contains("CREATE VIEW active_users"));
        assert!(schema.trim_end().ends_with(';'));
    }

    #[test]
    fn rejects_write_and_ddl_statements_before_touching_db() {
        // Use a non-existent DB path to prove the AST guard rejects writes BEFORE opening SQLite.
        let missing_db = Path::new("/tmp/omegaz-nonexistent-should-never-open.db");

        for sql in [
            "DROP TABLE users",
            "DELETE FROM users WHERE id = 1",
            "INSERT INTO users (id, name) VALUES (4, 'Eve')",
            "UPDATE users SET name = 'Mallory' WHERE id = 1",
        ] {
            let err = run_read_only_sqlite(missing_db, sql, 100).unwrap_err();
            let msg = err.to_string();
            assert!(
                !msg.contains("Failed to open SQLite database"),
                "expected AST guard to block `{sql}` before opening DB, got: {msg}"
            );
        }
    }
}
