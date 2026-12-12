import { useState, type FormEvent, type ReactNode } from "react";
import { formatIpcError, ragSearch, sqlCheck } from "../ipc";
import type {
  ProfileSummaryDto,
  RagHit,
  SqlCheckDto,
} from "../types";

interface WorkbenchViewProps {
  activeProfile: ProfileSummaryDto | null;
  isTauri: boolean;
}

const SQL_EXAMPLES: { label: string; sql: string }[] = [
  {
    label: "SELECT",
    sql: "SELECT id, title, created_at FROM notes ORDER BY created_at DESC LIMIT 20;",
  },
  {
    label: "CTE",
    sql: "WITH recent AS (SELECT * FROM events WHERE ok = 1) SELECT count(*) FROM recent;",
  },
  {
    label: "DROP",
    sql: "DROP TABLE users;",
  },
  {
    label: "UPDATE",
    sql: "UPDATE profiles SET privacy = 'open' WHERE name = 'default';",
  },
];

function escapeRegExp(text: string): string {
  return text.replace(/[.*+?^${}()|[\]\\]/g, "\\$&");
}

function renderHighlightedSnippet(snippet: string, query: string): ReactNode {
  const terms = query
    .trim()
    .split(/\s+/)
    .map((t) => t.replace(/^["']|["']$/g, ""))
    .filter((t) => t.length >= 2);

  if (terms.length === 0) return snippet;

  const pattern = new RegExp(`(${terms.map(escapeRegExp).join("|")})`, "gi");
  const parts = snippet.split(pattern);

  return parts.map((part, idx) =>
    idx % 2 === 1 ? (
      <mark key={idx} className="rag-highlight">
        {part}
      </mark>
    ) : (
      <span key={idx}>{part}</span>
    )
  );
}

export function WorkbenchView({
  activeProfile,
  isTauri,
}: WorkbenchViewProps) {
  // SQL AST Guard state
  const [sqlInput, setSqlInput] = useState(SQL_EXAMPLES[0].sql);
  const [sqlResult, setSqlResult] = useState<SqlCheckDto | null>(null);
  const [sqlError, setSqlError] = useState<string | null>(null);
  const [isCheckingSql, setIsCheckingSql] = useState(false);

  // Knowledge RAG Search state
  const [ragQuery, setRagQuery] = useState("");
  const [lastSearchedQuery, setLastSearchedQuery] = useState("");
  const [ragHits, setRagHits] = useState<RagHit[]>([]);
  const [hasSearchedRag, setHasSearchedRag] = useState(false);
  const [ragError, setRagError] = useState<string | null>(null);
  const [isSearchingRag, setIsSearchingRag] = useState(false);

  const handleValidateSql = async () => {
    const trimmed = sqlInput.trim();
    if (!trimmed || !isTauri || isCheckingSql) return;

    setIsCheckingSql(true);
    setSqlError(null);
    try {
      const res = await sqlCheck(trimmed);
      setSqlResult(res);
    } catch (err) {
      setSqlResult(null);
      setSqlError(formatIpcError(err));
    } finally {
      setIsCheckingSql(false);
    }
  };

  const handleRagSearch = async (e?: FormEvent) => {
    e?.preventDefault();
    const trimmed = ragQuery.trim();
    if (!trimmed || !isTauri || isSearchingRag) return;

    setIsSearchingRag(true);
    setRagError(null);
    try {
      const hits = await ragSearch(activeProfile?.name ?? "", trimmed);
      setRagHits(hits);
      setLastSearchedQuery(trimmed);
      setHasSearchedRag(true);
    } catch (err) {
      setRagHits([]);
      setRagError(formatIpcError(err));
      setHasSearchedRag(true);
    } finally {
      setIsSearchingRag(false);
    }
  };

  return (
    <div className="workbench-view">
      <div className="workbench-container">
        {/* SQL Read-Only AST Guard */}
        <section className="card" aria-label="SQL Read-Only AST Guard">
          <div className="card-header">
            <div>
              <div className="card-title-row">
                <h2 className="card-title">SQL Read-Only AST Guard</h2>
                <span className="pill is-muted">read-only check</span>
              </div>
              <p className="card-desc">
                Parses SQL statements via AST and blocks write, DDL, or
                destructive operations before execution.
              </p>
            </div>
          </div>

          <div className="workbench-examples">
            <span className="workbench-examples-label">Samples:</span>
            {SQL_EXAMPLES.map((ex) => (
              <button
                key={ex.label}
                type="button"
                className="icon-btn"
                onClick={() => {
                  setSqlInput(ex.sql);
                  setSqlResult(null);
                  setSqlError(null);
                }}
              >
                {ex.label}
              </button>
            ))}
          </div>

          <textarea
            className="workbench-textarea"
            value={sqlInput}
            onChange={(e) => setSqlInput(e.target.value)}
            placeholder="Enter SQL to validate (e.g. SELECT * FROM items LIMIT 10;)"
            rows={4}
            spellCheck={false}
          />

          <div className="workbench-actions">
            <span className="composer-hint">
              {isTauri
                ? "Validates statement kinds without executing against a database."
                : "Tauri runtime required to run SQL AST validation."}
            </span>
            <div className="workbench-btn-group">
              <button
                type="button"
                className="btn"
                onClick={() => {
                  setSqlInput("");
                  setSqlResult(null);
                  setSqlError(null);
                }}
                disabled={sqlInput.length === 0 && !sqlResult && !sqlError}
              >
                Clear
              </button>
              <button
                type="button"
                className="btn btn-primary"
                onClick={() => void handleValidateSql()}
                disabled={!isTauri || isCheckingSql || sqlInput.trim().length === 0}
              >
                {isCheckingSql ? "Validating…" : "Validate SQL"}
              </button>
            </div>
          </div>

          {sqlError && (
            <div className="inline-alert is-error" role="alert">
              <span>{sqlError}</span>
            </div>
          )}

          {sqlResult && (
            <div
              className={`sql-result ${
                sqlResult.allowed ? "is-pass" : "is-blocked"
              }`}
              role="status"
            >
              <div className="sql-result-header">
                <span
                  className={`status-badge ${
                    sqlResult.allowed ? "is-pass" : "is-blocked"
                  }`}
                >
                  {sqlResult.allowed ? "PASS" : "BLOCKED"}
                </span>
                {sqlResult.statement_kinds.length > 0 && (
                  <div className="tag-row">
                    {sqlResult.statement_kinds.map((kind, idx) => (
                      <span key={`${kind}-${idx}`} className="pill">
                        {kind}
                      </span>
                    ))}
                  </div>
                )}
              </div>
              <p className="sql-result-message">{sqlResult.message}</p>
            </div>
          )}
        </section>

        {/* Knowledge RAG Search (FTS5) */}
        <section className="card" aria-label="Knowledge RAG Search">
          <div className="card-header">
            <div>
              <div className="card-title-row">
                <h2 className="card-title">Knowledge RAG Search</h2>
                <span className="pill is-muted">FTS5</span>
                <span className="pill is-accent">
                  profile:{activeProfile?.name ?? "default"}
                </span>
              </div>
              <p className="card-desc">
                Full-text search across saved learnings and profile knowledge
                documents.
              </p>
            </div>
          </div>

          <form className="rag-search-form" onSubmit={(e) => void handleRagSearch(e)}>
            <input
              type="text"
              className="workbench-input"
              value={ragQuery}
              onChange={(e) => setRagQuery(e.target.value)}
              placeholder={
                isTauri
                  ? "Search profile knowledge (e.g. architecture, sqlite, auth)…"
                  : "Tauri runtime required to search local FTS5 index"
              }
              disabled={!isTauri || isSearchingRag}
            />
            <button
              type="submit"
              className="btn btn-primary"
              disabled={!isTauri || isSearchingRag || ragQuery.trim().length === 0}
            >
              {isSearchingRag ? "Searching…" : "Search"}
            </button>
          </form>

          {ragError && (
            <div className="inline-alert is-error" role="alert">
              <span>{ragError}</span>
            </div>
          )}

          {hasSearchedRag && !ragError && (
            <div className="rag-results-wrap">
              <div className="section-header">
                <span className="section-title">
                  Results for &ldquo;{lastSearchedQuery}&rdquo;
                </span>
                <span className="pill is-muted">
                  {ragHits.length} {ragHits.length === 1 ? "match" : "matches"}
                </span>
              </div>

              {ragHits.length === 0 ? (
                <div className="git-empty">
                  No matching notes found in profile{" "}
                  <code>{activeProfile?.name ?? "default"}</code>.
                </div>
              ) : (
                <div className="rag-hit-list">
                  {ragHits.map((hit, idx) => (
                    <article
                      key={`${hit.path}-${idx}`}
                      className="rag-hit-card"
                    >
                      <div className="rag-hit-header">
                        <span className="rag-hit-title">
                          {hit.title || "Untitled note"}
                        </span>
                        <span className="pill is-muted">
                          score {hit.score.toFixed(2)}
                        </span>
                      </div>
                      <div className="rag-hit-path" title={hit.path}>
                        {hit.path}
                      </div>
                      <p className="rag-hit-snippet">
                        {renderHighlightedSnippet(
                          hit.snippet,
                          lastSearchedQuery
                        )}
                      </p>
                    </article>
                  ))}
                </div>
              )}
            </div>
          )}
        </section>
      </div>
    </div>
  );
}
