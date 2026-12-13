import type { ReactNode } from "react";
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

  const row = (path: string, name: string, depth: number, isDir: boolean): ReactNode => {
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
    return (
      <button
        type="button"
        className={`cf-tree-row ${showingFile && active === path ? "is-active" : ""} ${change ? `is-${change}` : ""}`}
        style={{ paddingLeft: 8 + depth * 14 }}
        onClick={() => (isDir ? files.toggleDir(path) : files.openFile(path))}
        aria-expanded={isDir ? isOpenDir : undefined}
        aria-label={label}
        title={path}
        disabled={change === "deleted"}
      >
        {isDir ? (
          <Icon name={isOpenDir ? "chevron-down" : "chevron-right"} size={11} />
        ) : (
          <span className="cf-tree-spacer" />
        )}
        <span className="cf-tree-name">{name}</span>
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
    const pad = { paddingLeft: 12 + depth * 14 };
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
        {files.changedOnly
          ? changedPaths.length === 0
            ? <div className="cf-tree-note">No changes yet.</div>
            : changedPaths.map((p) => <div key={p}>{row(p, p, 0, false)}</div>)
          : renderDir("", 0)}
      </div>
    </aside>
  );
}
