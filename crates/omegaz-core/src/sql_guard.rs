use anyhow::{Result, bail};
use serde::{Deserialize, Serialize};
use sqlparser::ast::{Query, SetExpr, Statement};
use sqlparser::dialect::GenericDialect;
use sqlparser::parser::Parser;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SqlAuditReport {
    pub statement_count: usize,
    pub statement_kinds: Vec<String>,
}

/// Validate that `sql` is a single, strictly read-only SQL statement.
/// Rejects empty SQL, syntax errors, multi-statement batches, and any write/DDL/admin statement.
pub fn validate_read_only_sql(sql: &str) -> Result<SqlAuditReport> {
    let trimmed = sql.trim();
    if trimmed.is_empty() {
        bail!("SQL ว่างเปล่า: กรุณาระบุคำสั่ง SQL แบบอ่านอย่างเดียว (Empty SQL is not allowed)");
    }

    let dialect = GenericDialect {};
    let statements = Parser::parse_sql(&dialect, trimmed)
        .map_err(|err| anyhow::anyhow!("ไม่สามารถแยกวิเคราะห์คำสั่ง SQL ได้ (SQL parse error): {err}"))?;

    if statements.is_empty() {
        bail!("ไม่พบคำสั่ง SQL ที่ใช้งานได้ (No SQL statement found)");
    }

    if statements.len() != 1 {
        bail!(
            "ไม่อนุญาตให้รันหลายคำสั่ง SQL พร้อมกัน (พบ {} คำสั่ง; Multiple SQL statements are blocked for read-only safety)",
            statements.len()
        );
    }

    let mut kinds = Vec::new();
    validate_statement(&statements[0], &mut kinds)?;

    Ok(SqlAuditReport {
        statement_count: statements.len(),
        statement_kinds: kinds,
    })
}

fn validate_statement(stmt: &Statement, kinds: &mut Vec<String>) -> Result<()> {
    match stmt {
        Statement::Query(query) => {
            validate_query(query)?;
            kinds.push("Query".to_string());
            Ok(())
        }
        Statement::Explain { statement, .. } => {
            kinds.push("Explain".to_string());
            validate_statement(statement, kinds)
        }
        Statement::ShowTables { .. } => {
            kinds.push("ShowTables".to_string());
            Ok(())
        }
        Statement::ShowColumns { .. } => {
            kinds.push("ShowColumns".to_string());
            Ok(())
        }
        Statement::ShowVariable { .. } => {
            kinds.push("ShowVariable".to_string());
            Ok(())
        }
        other => {
            let kind = statement_kind_name(other);
            bail!(
                "บล็อกคำสั่ง SQL ที่ไม่ใช่แบบอ่านอย่างเดียว: {kind} (Only read-only SELECT/EXPLAIN/SHOW statements are allowed)"
            );
        }
    }
}

fn validate_query(query: &Query) -> Result<()> {
    if !query.locks.is_empty() {
        bail!(
            "ไม่อนุญาตให้ใช้ locking clause (เช่น FOR UPDATE) ในโหมดอ่านอย่างเดียว (Row-locking clauses are blocked in read-only mode)"
        );
    }

    if let Some(with) = &query.with {
        for cte in &with.cte_tables {
            validate_query(&cte.query)?;
        }
    }

    validate_set_expr(&query.body)
}

fn validate_set_expr(body: &SetExpr) -> Result<()> {
    match body {
        SetExpr::Select(select) => {
            if select.into.is_some() {
                bail!(
                    "ไม่อนุญาตให้ใช้ SELECT ... INTO ในโหมดอ่านอย่างเดียว (SELECT INTO creates a table and is blocked)"
                );
            }
            Ok(())
        }
        SetExpr::Query(subquery) => validate_query(subquery),
        SetExpr::SetOperation { left, right, .. } => {
            validate_set_expr(left)?;
            validate_set_expr(right)
        }
        SetExpr::Values(_) | SetExpr::Table(_) => Ok(()),
        _ => {
            bail!(
                "บล็อกคำสั่งเขียนข้อมูลภายใน CTE/Query (Data-modifying CTEs/subqueries are blocked in read-only mode)"
            );
        }
    }
}

fn statement_kind_name(stmt: &Statement) -> String {
    let debug = format!("{stmt:?}");
    debug
        .split(|c: char| !c.is_ascii_alphanumeric() && c != '_')
        .next()
        .filter(|s| !s.is_empty())
        .unwrap_or("Unknown")
        .to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn allows_valid_select_cte_explain_and_show() {
        let select_report =
            validate_read_only_sql("SELECT id, name FROM users WHERE active = true").unwrap();
        assert_eq!(select_report.statement_count, 1);
        assert_eq!(select_report.statement_kinds, vec!["Query"]);

        let cte_report = validate_read_only_sql(
            "WITH recent_orders AS (SELECT id, user_id FROM orders) SELECT * FROM recent_orders",
        )
        .unwrap();
        assert_eq!(cte_report.statement_count, 1);
        assert_eq!(cte_report.statement_kinds, vec!["Query"]);

        let explain_report =
            validate_read_only_sql("EXPLAIN SELECT * FROM users LIMIT 10").unwrap();
        assert_eq!(explain_report.statement_count, 1);
        assert_eq!(explain_report.statement_kinds, vec!["Explain", "Query"]);

        let show_tables = validate_read_only_sql("SHOW TABLES").unwrap();
        assert_eq!(show_tables.statement_kinds, vec!["ShowTables"]);
    }

    #[test]
    fn blocks_write_and_ddl_statements() {
        let blocked = [
            "DROP TABLE users",
            "DELETE FROM users WHERE id = 1",
            "UPDATE users SET active = false",
            "INSERT INTO users (name) VALUES ('alice')",
            "ALTER TABLE users ADD COLUMN role TEXT",
            "CREATE TABLE tmp (id INT)",
            "TRUNCATE TABLE users",
            "GRANT ALL ON users TO public",
            "SET search_path TO public",
        ];

        for sql in blocked {
            assert!(
                validate_read_only_sql(sql).is_err(),
                "expected SQL to be blocked: {sql}"
            );
        }
    }

    #[test]
    fn blocks_multi_statement_explain_write_and_empty_sql() {
        assert!(validate_read_only_sql("").is_err());
        assert!(validate_read_only_sql("   ").is_err());
        assert!(validate_read_only_sql("SELECT 1; DROP TABLE users;").is_err());
        assert!(validate_read_only_sql("EXPLAIN DELETE FROM users WHERE id = 1").is_err());
        assert!(validate_read_only_sql("SELECT * INTO backup_users FROM users").is_err());
        assert!(validate_read_only_sql("SELECT * FROM users FOR UPDATE").is_err());
        assert!(validate_read_only_sql("SELECT FROM ???").is_err());
    }
}
