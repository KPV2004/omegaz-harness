import { useCallback, useEffect, useState } from "react";
import { formatIpcError, gitModStatus } from "../ipc";
import type { GitModStatusDto } from "../types";
import { Icon } from "./Icon";

interface GitModPanelProps {
  isTauri: boolean;
  activeModName?: string | null;
}

const PREVIEW_GIT_STATUS: GitModStatusDto = {
  repo_root: "~/workspace/omegaz-harness",
  branch: "main",
  files: [
    { status: "M", path: "apps/desktop/src/components/ChatView.tsx" },
    { status: "A", path: "apps/desktop/src/components/GitModPanel.tsx" },
    { status: "D", path: "docs/legacy-notes.md" },
    { status: "??", path: "apps/desktop/src/components/WorkbenchView.tsx" },
  ],
  diff_preview: [
    "diff --git a/apps/desktop/src/components/ChatView.tsx b/apps/desktop/src/components/ChatView.tsx",
    "index 4a1b9c2..8f3d1e0 100644",
    "--- a/apps/desktop/src/components/ChatView.tsx",
    "+++ b/apps/desktop/src/components/ChatView.tsx",
    "@@ -42,6 +42,9 @@ export function ChatView({",
    "   const effectiveProvider =",
    "     providerOverride ?? activeProfile?.provider ?? \"default\";",
    " ",
    "-  // Legacy single-shot prompt without knowledge retrieval",
    "+  // Supports Knowledge RAG toggle, tool badges, and /learn capture",
    "+  const ragLabel = useRag ? \"RAG On\" : \"RAG Off\";",
    " ",
    "   const handleSubmit = () => {",
  ].join("\n"),
};

function getStatusBadgeClass(status: string): string {
  const code = status.trim();
  if (code === "??") return "git-status-badge is-untracked";
  if (code.includes("D")) return "git-status-badge is-del";
  if (code.includes("A")) return "git-status-badge is-add";
  if (code.includes("M") || code.includes("R")) return "git-status-badge is-mod";
  return "git-status-badge";
}

function getDiffLineClass(line: string): string {
  if (
    line.startsWith("diff --git") ||
    line.startsWith("index ") ||
    line.startsWith("--- ") ||
    line.startsWith("+++ ")
  ) {
    return "diff-line is-meta";
  }
  if (line.startsWith("@@")) {
    return "diff-line is-hunk";
  }
  if (line.startsWith("+")) {
    return "diff-line is-add";
  }
  if (line.startsWith("-")) {
    return "diff-line is-del";
  }
  return "diff-line";
}

export function GitModPanel({ isTauri, activeModName }: GitModPanelProps) {
  const [data, setData] = useState<GitModStatusDto | null>(
    isTauri ? null : PREVIEW_GIT_STATUS
  );
  const [isLoading, setIsLoading] = useState(false);
  const [error, setError] = useState<string | null>(null);

  const loadStatus = useCallback(async () => {
    if (!isTauri) {
      setData(PREVIEW_GIT_STATUS);
      setError(null);
      return;
    }

    setIsLoading(true);
    setError(null);
    try {
      const result = await gitModStatus();
      setData(result);
    } catch (err) {
      setError(formatIpcError(err));
    } finally {
      setIsLoading(false);
    }
  }, [isTauri]);

  useEffect(() => {
    void loadStatus();
  }, [loadStatus]);

  const diffLines = data?.diff_preview
    ? data.diff_preview.split("\n")
    : [];

  return (
    <div className="git-mod-panel">
      <div className="git-mod-header">
        <div className="git-mod-title-block">
          <div className="card-title-row">
            <span className="gui-slot-label">GUI Mod · Git Status &amp; Diff</span>
            {!isTauri && <span className="pill is-muted">browser preview</span>}
            {activeModName && (
              <span className="pill is-muted">mod:{activeModName}</span>
            )}
          </div>
          <div className="git-mod-meta">
            {data ? (
              <>
                <span className="pill is-accent" title="Current Git branch">
                  <Icon name="git-branch" size={11} /> {data.branch || "HEAD"}
                </span>
                <span className="git-repo-path" title={data.repo_root}>
                  {data.repo_root}
                </span>
              </>
            ) : (
              <span className="git-repo-path">
                {isLoading ? "Inspecting repository…" : "Repository status unavailable"}
              </span>
            )}
          </div>
        </div>

        <button
          type="button"
          className="icon-btn"
          onClick={() => void loadStatus()}
          disabled={isLoading}
          title="Refresh git status and diff preview"
        >
          {isLoading ? "Refreshing…" : "Refresh"}
        </button>
      </div>

      {error && (
        <div className="inline-alert is-error" role="alert">
          <span>{error}</span>
          <button
            type="button"
            className="section-action"
            onClick={() => void loadStatus()}
          >
            Retry
          </button>
        </div>
      )}

      {data && (
        <div className="git-mod-grid">
          <div className="git-files-section">
            <div className="section-header">
              <span className="section-title">Changed Files</span>
              <span className="pill is-muted">{data.files.length}</span>
            </div>

            {data.files.length === 0 ? (
              <div className="git-empty">
                Working tree clean — no uncommitted changes.
              </div>
            ) : (
              <ul className="git-file-list">
                {data.files.map((file, idx) => (
                  <li key={`${file.status}-${file.path}-${idx}`} className="git-file-row">
                    <span className={getStatusBadgeClass(file.status)}>
                      {file.status}
                    </span>
                    <span className="git-file-path" title={file.path}>
                      {file.path}
                    </span>
                  </li>
                ))}
              </ul>
            )}
          </div>

          <div className="git-diff-section">
            <div className="section-header">
              <span className="section-title">Unified Diff Preview</span>
              <span className="pill is-muted">
                {diffLines.length} {diffLines.length === 1 ? "line" : "lines"}
              </span>
            </div>

            {data.diff_preview.trim().length === 0 ? (
              <div className="git-empty">No unified diff preview available.</div>
            ) : (
              <pre className="diff-viewer" aria-label="Unified diff preview">
                {diffLines.map((line, idx) => (
                  <div key={idx} className={getDiffLineClass(line)}>
                    {line.length > 0 ? line : " "}
                  </div>
                ))}
              </pre>
            )}
          </div>
        </div>
      )}
    </div>
  );
}
