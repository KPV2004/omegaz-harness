import { useCallback, useEffect, useMemo, useState, type ReactNode } from "react";
import {
  coworkChanges,
  coworkFileVersions,
  coworkListDir,
  coworkReadFile,
  coworkWriteFile,
  formatIpcError,
} from "../ipc";
import type {
  CoworkTask,
  DirEntry,
  FileContent,
  FileVersions,
  SandboxFileChange,
} from "../types";
import { CodeEditor, DiffView } from "./codemirror";
import { Icon } from "./Icon";

type ChangeKind = SandboxFileChange["kind"];

const CHANGE_LETTER: Record<ChangeKind, string> = { added: "A", modified: "M", deleted: "D" };

interface OpenFile {
  file: FileContent | null;
  /** editor text; differs from file.content when there are unsaved edits */
  draft: string;
  error: string | null;
  loading: boolean;
  /** bumped to remount the editor after a reload or save */
  generation: number;
}

interface Props {
  task: CoworkTask;
  isTauri: boolean;
  /** the agent is running a step: files are read-only meanwhile */
  agentRunning: boolean;
  /** bump to reload the tree and markers (after each step) */
  refreshKey: number;
  onTaskUpdated: (task: CoworkTask) => void;
}

/**
 * The task's files: folder tree with change markers, an editor that saves into the
 * sandbox copy, and a diff of each file against the task's start or the real project.
 */
export function CoworkFiles({ task, isTauri, agentRunning, refreshKey, onTaskUpdated }: Props) {
  const [dirs, setDirs] = useState<Record<string, DirEntry[]>>({});
  const [expanded, setExpanded] = useState<Set<string>>(new Set([""]));
  const [root, setRoot] = useState<{ kind: "sandbox" | "workspace"; editable: boolean } | null>(null);
  const [treeError, setTreeError] = useState<string | null>(null);
  const [changes, setChanges] = useState<Record<string, ChangeKind>>({});
  const [changedOnly, setChangedOnly] = useState(false);
  const [tabs, setTabs] = useState<string[]>([]);
  const [active, setActive] = useState<string | null>(null);
  const [open, setOpen] = useState<Record<string, OpenFile>>({});
  const [mode, setMode] = useState<"edit" | "diff">("edit");
  const [against, setAgainst] = useState<"baseline" | "workspace">("baseline");
  const [layout, setLayout] = useState<"split" | "unified">("split");
  const [versions, setVersions] = useState<FileVersions | null>(null);
  const [diffError, setDiffError] = useState<string | null>(null);
  const [saving, setSaving] = useState(false);

  const loadDir = useCallback(
    async (path: string) => {
      if (!isTauri) return;
      try {
        const listing = await coworkListDir(task.id, path);
        setRoot({ kind: listing.root, editable: listing.editable });
        setDirs((d) => ({ ...d, [path]: listing.entries }));
        setTreeError(null);
      } catch (e) {
        setTreeError(formatIpcError(e));
      }
    },
    [isTauri, task.id]
  );

  // (re)load every expanded folder and the change markers
  useEffect(() => {
    for (const path of expanded) void loadDir(path);
    if (isTauri && task.sandbox) {
      coworkChanges(task.id)
        .then((cs) =>
          setChanges(Object.fromEntries(cs.files.map((f) => [f.path, f.kind])))
        )
        .catch(() => setChanges({}));
    }
    // expanded folders are reloaded on refresh, not on every toggle
  }, [loadDir, refreshKey, task.sandbox, isTauri, task.id]);

  const toggleDir = (path: string) => {
    setExpanded((prev) => {
      const next = new Set(prev);
      if (next.has(path)) next.delete(path);
      else {
        next.add(path);
        if (!dirs[path]) void loadDir(path);
      }
      return next;
    });
  };

  const loadFile = useCallback(
    async (path: string) => {
      setOpen((o) => ({
        ...o,
        [path]: { file: null, draft: "", error: null, loading: true, generation: (o[path]?.generation ?? 0) + 1 },
      }));
      try {
        const file = await coworkReadFile(task.id, path);
        setOpen((o) => ({
          ...o,
          [path]: { file, draft: file.content ?? "", error: null, loading: false, generation: (o[path]?.generation ?? 0) + 1 },
        }));
      } catch (e) {
        setOpen((o) => ({
          ...o,
          [path]: { file: null, draft: "", error: formatIpcError(e), loading: false, generation: (o[path]?.generation ?? 0) + 1 },
        }));
      }
    },
    [task.id]
  );

  const openFile = (path: string) => {
    setTabs((t) => (t.includes(path) ? t : [...t, path]));
    setActive(path);
    if (!open[path]) void loadFile(path);
  };

  const closeTab = (path: string) => {
    const f = open[path];
    if (f?.file && f.draft !== (f.file.content ?? "") && !window.confirm(`Discard unsaved edits to ${path}?`)) {
      return;
    }
    setTabs((t) => {
      const next = t.filter((p) => p !== path);
      if (active === path) setActive(next[next.length - 1] ?? null);
      return next;
    });
    setOpen((o) => {
      const next = { ...o };
      delete next[path];
      return next;
    });
  };

  const current = active ? open[active] : null;
  const dirty = Boolean(current?.file && current.draft !== (current.file.content ?? ""));
  const editable = Boolean(root?.editable) && !agentRunning;

  const save = useCallback(async () => {
    if (!active || !current?.file || !editable || saving) return;
    setSaving(true);
    try {
      const saved = await coworkWriteFile(task.id, active, current.draft, current.file.version);
      setOpen((o) => ({
        ...o,
        [active]: {
          ...o[active],
          file: { ...current.file!, content: current.draft, version: saved.version },
          error: null,
        },
      }));
      onTaskUpdated(saved.task);
      coworkChanges(task.id)
        .then((cs) => setChanges(Object.fromEntries(cs.files.map((f) => [f.path, f.kind]))))
        .catch(() => undefined);
    } catch (e) {
      setOpen((o) => ({ ...o, [active]: { ...o[active], error: formatIpcError(e) } }));
    } finally {
      setSaving(false);
    }
  }, [active, current, editable, saving, task.id, onTaskUpdated]);

  // the diff for the active file
  useEffect(() => {
    if (mode !== "diff" || !active || root?.kind !== "sandbox") {
      setVersions(null);
      return;
    }
    let cancelled = false;
    setDiffError(null);
    coworkFileVersions(task.id, active, against)
      .then((v) => !cancelled && setVersions(v))
      .catch((e) => !cancelled && setDiffError(formatIpcError(e)));
    return () => {
      cancelled = true;
    };
  }, [mode, active, against, root?.kind, task.id, refreshKey, open[active ?? ""]?.file?.version]);

  const changedPaths = useMemo(() => Object.keys(changes).sort(), [changes]);
  const edited = new Set(task.user_edited ?? []);

  const renderDir = (path: string, depth: number): ReactNode => {
    const entries = dirs[path];
    if (!entries) return <div className="cf-tree-note" style={{ paddingLeft: 12 + depth * 14 }}>Loading…</div>;
    if (entries.length === 0) return <div className="cf-tree-note" style={{ paddingLeft: 12 + depth * 14 }}>Empty</div>;
    return entries.map((e) => {
      const change = changes[e.path];
      const isOpenDir = expanded.has(e.path);
      // a folder holding changed files gets a dot
      const hasChangesInside = e.is_dir && changedPaths.some((p) => p.startsWith(`${e.path}/`));
      return (
        <div key={e.path}>
          <button
            type="button"
            className={`cf-tree-row ${active === e.path ? "is-active" : ""} ${change ? `is-${change}` : ""}`}
            style={{ paddingLeft: 8 + depth * 14 }}
            onClick={() => (e.is_dir ? toggleDir(e.path) : openFile(e.path))}
            aria-expanded={e.is_dir ? isOpenDir : undefined}
            title={e.path}
          >
            {e.is_dir ? (
              <Icon name={isOpenDir ? "chevron-down" : "chevron-right"} size={11} />
            ) : (
              <span className="cf-tree-spacer" />
            )}
            <span className="cf-tree-name">{e.name}</span>
            {hasChangesInside && <span className="cf-dot" aria-label="contains changes" />}
            {edited.has(e.path) && <span className="cf-you" title="Edited by you">you</span>}
            {change && <span className={`cf-mark is-${change}`}>{CHANGE_LETTER[change]}</span>}
          </button>
          {e.is_dir && isOpenDir && renderDir(e.path, depth + 1)}
        </div>
      );
    });
  };

  const readOnlyReason = !root
    ? null
    : root.kind === "workspace"
      ? "Read-only: this is your project. The sandbox copy you can edit is made when the first step runs."
      : agentRunning
        ? "Read-only while the agent works. Pause the task to edit."
        : null;

  return (
    <section className="cf" aria-label="Task files">
      <aside className="cf-tree" aria-label="Folder tree">
        <div className="cf-tree-head">
          <span className="cf-tree-title">{root?.kind === "workspace" ? "Project" : "Sandbox"}</span>
          <label className="cf-check">
            <input type="checkbox" checked={changedOnly} onChange={(e) => setChangedOnly(e.target.checked)} />
            Changed only
          </label>
          <button type="button" className="cwc-icon" onClick={() => expanded.forEach((p) => void loadDir(p))} aria-label="Refresh files" title="Refresh">
            <Icon name="refresh" size={12} />
          </button>
        </div>
        {treeError && <div className="cf-tree-note is-error">{treeError}</div>}
        <div className="cf-tree-body">
          {changedOnly ? (
            changedPaths.length === 0 ? (
              <div className="cf-tree-note">No changes yet.</div>
            ) : (
              changedPaths.map((p) => (
                <button
                  key={p}
                  type="button"
                  className={`cf-tree-row ${active === p ? "is-active" : ""} is-${changes[p]}`}
                  onClick={() => changes[p] !== "deleted" && openFile(p)}
                  disabled={changes[p] === "deleted"}
                  title={p}
                >
                  <span className="cf-tree-name">{p}</span>
                  {edited.has(p) && <span className="cf-you">you</span>}
                  <span className={`cf-mark is-${changes[p]}`}>{CHANGE_LETTER[changes[p]]}</span>
                </button>
              ))
            )
          ) : (
            renderDir("", 0)
          )}
        </div>
      </aside>

      <div className="cf-main">
        {tabs.length === 0 ? (
          <div className="cf-empty">
            Pick a file in the tree to view it
            {root?.kind === "sandbox" ? ", edit it, or see what changed." : "."}
          </div>
        ) : (
          <>
            <div className="cf-tabs" role="tablist" aria-label="Open files">
              {tabs.map((p) => {
                const f = open[p];
                const isDirty = Boolean(f?.file && f.draft !== (f.file.content ?? ""));
                return (
                  <div key={p} className={`cf-tab ${active === p ? "is-active" : ""}`}>
                    <button type="button" role="tab" aria-selected={active === p} onClick={() => setActive(p)} title={p}>
                      {p.split("/").pop()}
                      {isDirty && <span className="cf-dirty" aria-label="unsaved">●</span>}
                    </button>
                    <button type="button" className="cf-tab-close" onClick={() => closeTab(p)} aria-label={`Close ${p}`}>
                      <Icon name="x" size={10} />
                    </button>
                  </div>
                );
              })}
            </div>

            <div className="cf-toolbar">
              <div className="sc-seg" role="radiogroup" aria-label="View">
                {(["edit", "diff"] as const).map((m) => (
                  <button
                    key={m}
                    type="button"
                    role="radio"
                    aria-checked={mode === m}
                    className={mode === m ? "is-selected" : ""}
                    onClick={() => setMode(m)}
                    disabled={m === "diff" && root?.kind !== "sandbox"}
                  >
                    {m === "edit" ? (editable ? "Edit" : "View") : "Diff"}
                  </button>
                ))}
              </div>
              {mode === "diff" ? (
                <>
                  <select className="settings-select cf-select" value={against} onChange={(e) => setAgainst(e.target.value as "baseline" | "workspace")} aria-label="Compare against">
                    <option value="baseline">vs. task start</option>
                    <option value="workspace">vs. your project now</option>
                  </select>
                  <select className="settings-select cf-select" value={layout} onChange={(e) => setLayout(e.target.value as "split" | "unified")} aria-label="Diff layout">
                    <option value="split">Side by side</option>
                    <option value="unified">Inline</option>
                  </select>
                </>
              ) : (
                <>
                  <span className="cf-path">{active}</span>
                  <button
                    type="button"
                    className="btn btn-primary"
                    onClick={() => void save()}
                    disabled={!editable || !dirty || saving}
                    title={editable ? "Save to the sandbox copy (⌘S)" : readOnlyReason ?? undefined}
                  >
                    {saving ? "Saving…" : "Save"}
                  </button>
                </>
              )}
            </div>

            {readOnlyReason && mode === "edit" && <div className="cf-note">{readOnlyReason}</div>}
            {current?.error && (
              <div className="cf-note is-error" role="alert">
                {current.error}
                {active && (
                  <button type="button" className="link-btn" onClick={() => void loadFile(active)}>
                    Reload
                  </button>
                )}
              </div>
            )}

            <div className="cf-view">
              {mode === "diff" ? (
                diffError ? (
                  <div className="cf-empty is-error">{diffError}</div>
                ) : !versions ? (
                  <div className="cf-empty">Loading diff…</div>
                ) : versions.binary ? (
                  <div className="cf-empty">Binary or very large file: no text diff.</div>
                ) : versions.original === versions.current ? (
                  <div className="cf-empty">No differences.</div>
                ) : (
                  <DiffView original={versions.original} current={versions.current} filename={active ?? ""} layout={layout} />
                )
              ) : !current || current.loading ? (
                <div className="cf-empty">Loading…</div>
              ) : !current.file ? null : current.file.binary ? (
                <div className="cf-empty">Binary file: can't be shown as text.</div>
              ) : current.file.too_large ? (
                <div className="cf-empty">Over 1 MB: too large for the editor.</div>
              ) : (
                <CodeEditor
                  key={`${active}-${current.generation}-${editable}`}
                  value={current.draft}
                  filename={active ?? ""}
                  readOnly={!editable}
                  onChange={(text) =>
                    active && setOpen((o) => ({ ...o, [active]: { ...o[active], draft: text } }))
                  }
                  onSave={() => void save()}
                />
              )}
            </div>
          </>
        )}
      </div>
    </section>
  );
}
