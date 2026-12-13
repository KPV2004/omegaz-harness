import type { ReactNode } from "react";
import { fileVisual, folderVisual } from "./fileIcons";
import { Icon } from "./Icon";
import type { ChangeKind, CoworkFilesState } from "./useCoworkFiles";

const CHANGE_LETTER: Record<ChangeKind, string> = { added: "A", modified: "M", deleted: "D" };
const CHANGE_WORD: Record<ChangeKind, string> = { added: "new", modified: "changed", deleted: "deleted" };

/**
 * The task's folder tree, docked on the left of the Cowork page: A / M / D markers update
 * after every step, so you can watch what the agent touches while the timeline runs.
 */
export function CoworkFilesTree({ files, onClose }: { files: CoworkFilesState; onClose: () => void }) {
  const { dirs, expanded, changes, changedPaths, userEdited, active, showingFile } = files;

  /** `dirHint`: the parent folder, shown dimmed (flat "Changed only" list) */
  const row = (
    path: string,
    name: string,
    depth: number,
    isDir: boolean,
    dirHint?: string
  ): ReactNode => {
    const change = changes[path];
    const isOpenDir = expanded.has(path);
    const hasChangesInside = isDir && changedPaths.some((p) => p.startsWith(`${path}/`));
    const label = [
      name,
      isDir ? (isOpenDir ? "folder, open" : "folder") : null,
      change ? CHANGE_WORD[change] : null,
      userEdited.has(path) ? "edited by you" : null,
    ]
      .filter(Boolean)
      .join(", ");
    const visual = isDir ? folderVisual(isOpenDir) : fileVisual(name);
    return (
      <button
        type="button"
        className={`cf-tree-row ${showingFile && active === path ? "is-active" : ""} ${change ? `is-${change}` : ""}`}
        onClick={() => (isDir ? files.toggleDir(path) : files.openFile(path))}
        aria-expanded={isDir ? isOpenDir : undefined}
        aria-label={label}
        title={path}
        disabled={change === "deleted"}
      >
        {Array.from({ length: depth }, (_, i) => (
          <span key={i} className="cf-guide" aria-hidden="true" />
        ))}
        <span className="cf-chevron" aria-hidden="true">
          {isDir && <Icon name={isOpenDir ? "chevron-down" : "chevron-right"} size={11} />}
        </span>
        <span className={`cf-icon cf-tone-${visual.tone}`} aria-hidden="true">
          <Icon name={visual.icon} size={14} />
        </span>
        <span className="cf-tree-name">
          {name}
          {dirHint && <span className="cf-tree-dir">{dirHint}</span>}
        </span>
        {hasChangesInside && <span className="cf-dot" aria-hidden="true" />}
        {userEdited.has(path) && <span className="cf-you" aria-hidden="true">you</span>}
        {change && (
          <span className={`cf-mark is-${change}`} aria-hidden="true">
            {CHANGE_LETTER[change]}
          </span>
        )}
      </button>
    );
  };

  const renderDir = (path: string, depth: number): ReactNode => {
    const entries = dirs[path];
    const pad = { paddingLeft: 30 + depth * 16 };
    if (!entries) return <div className="cf-tree-note" style={pad}>Loading…</div>;
    if (entries.length === 0) return <div className="cf-tree-note" style={pad}>Empty</div>;
    return entries.map((e) => (
      <div key={e.path}>
        {row(e.path, e.name, depth, e.is_dir)}
        {e.is_dir && expanded.has(e.path) && renderDir(e.path, depth + 1)}
      </div>
    ));
  };

  return (
    <aside className="cf-panel" aria-label="Task files">
      <div className="cf-tree-head">
        <span className="cf-tree-title">
          {files.root?.kind === "workspace" ? "Project" : "Files"}
          {changedPaths.length > 0 && <span className="cf-count">{changedPaths.length} changed</span>}
        </span>
        <button type="button" className="cwc-icon" onClick={files.refresh} aria-label="Refresh files" title="Refresh">
          <Icon name="refresh" size={12} />
        </button>
        <button type="button" className="cwc-icon" onClick={onClose} aria-label="Hide files" title="Hide files">
          <Icon name="x" size={12} />
        </button>
      </div>
      <div className="cf-search">
        <Icon name="search" size={12} />
        <input
          type="search"
          value={files.query}
          onChange={(e) => files.setQuery(e.target.value)}
          onKeyDown={(e) => {
            if (e.key === "Escape" && files.query) {
              e.preventDefault();
              files.setQuery("");
            }
          }}
          placeholder="Find a file"
          aria-label="Find a file"
          spellCheck={false}
        />
      </div>
      <label className="cf-check">
        <input
          type="checkbox"
          checked={files.changedOnly}
          onChange={(e) => files.setChangedOnly(e.target.checked)}
        />
        Changed only
      </label>
      {files.root?.kind === "workspace" && (
        <p className="cf-tree-note">Your project, read-only. The editable copy is made when the first step runs.</p>
      )}
      {files.treeError && <div className="cf-tree-note is-error">{files.treeError}</div>}
      <div className="cf-tree-body">
        {files.query.trim()
          ? files.found === null
            ? <div className="cf-tree-note">Searching…</div>
            : files.found.length === 0
              ? <div className="cf-tree-note">No files match “{files.query.trim()}”.</div>
              : files.found.map((e) => {
                  const cut = e.path.lastIndexOf("/");
                  return (
                    <div key={e.path}>
                      {row(e.path, e.name, 0, false, cut > 0 ? e.path.slice(0, cut) : undefined)}
                    </div>
                  );
                })
          : files.changedOnly
          ? changedPaths.length === 0
            ? <div className="cf-tree-note">No changes yet.</div>
            : changedPaths.map((p) => {
                const cut = p.lastIndexOf("/");
                return (
                  <div key={p}>
                    {row(p, p.slice(cut + 1), 0, false, cut > 0 ? p.slice(0, cut) : undefined)}
                  </div>
                );
              })
          : renderDir("", 0)}
      </div>
    </aside>
  );
}
