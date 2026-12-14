import { useCallback, useEffect, useRef, useState } from "react";
import { confirmDialog } from "./ConfirmDialog";
import {
  coworkAcceptFile,
  coworkChanges,
  coworkRejectFile,
  formatIpcError,
  openLocalFile,
} from "../ipc";
import type { CoworkTask, SandboxFileChange } from "../types";
import { DiffPreview } from "./DiffBlock";
import { HunkPicker } from "./HunkPicker";
import { Icon } from "./Icon";

type RowState =
  | { kind: "idle" }
  | { kind: "busy" }
  | { kind: "conflict"; message: string }
  | { kind: "error"; message: string };

/** New files that are deliverables (reports, data, notes) rather than code */
const OUTPUT_EXT = /\.(md|markdown|txt|csv|tsv|json|html?|pdf|png|jpe?g|svg|gif|xlsx|docx|pptx|ipynb)$/i;

/** How long a per-file Discard can still be undone before it really runs */
const DISCARD_UNDO_MS = 5000;

const KIND_LABEL: Record<SandboxFileChange["kind"], string> = {
  added: "New",
  modified: "Edited",
  deleted: "Deleted",
};

/**
 * The sandbox changeset: every file the agent changed, with its diff, to Apply to the
 * real workspace or Discard one by one. Nothing reaches the workspace until Apply.
 */
export function CoworkChanges({
  task,
  isTauri,
  refreshKey,
  live,
  onTaskUpdated,
  onPendingCount,
}: {
  task: CoworkTask;
  isTauri: boolean;
  /** bump to reload (after each step) */
  refreshKey: number;
  /** the agent is still working: show changes so far, no bulk actions */
  live: boolean;
  onTaskUpdated: (task: CoworkTask) => void;
  onPendingCount?: (n: number) => void;
}) {
  const [files, setFiles] = useState<SandboxFileChange[] | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [rows, setRows] = useState<Record<string, RowState>>({});
  const [open, setOpen] = useState<Record<string, boolean>>({});
  const [bulk, setBulk] = useState(false);
  // while the agent works the list is folded into one line
  const [expanded, setExpanded] = useState(!live);
  // per-file Discard waits DISCARD_UNDO_MS so a misclick next to Apply can be undone
  const [discarding, setDiscarding] = useState<Record<string, true>>({});
  const discardTimers = useRef(new Map<string, ReturnType<typeof setTimeout>>());

  const load = useCallback(async () => {
    if (!isTauri || !task.sandbox) return;
    try {
      const cs = await coworkChanges(task.id);
      setFiles(cs.files);
      setError(null);
    } catch (err) {
      setError(formatIpcError(err));
    }
  }, [isTauri, task.id, task.sandbox]);

  useEffect(() => {
    void load();
  }, [load, refreshKey]);

  useEffect(() => {
    onPendingCount?.(files?.length ?? 0);
  }, [files, onPendingCount]);

  const setRow = (path: string, state: RowState) =>
    setRows((prev) => ({ ...prev, [path]: state }));

  const accept = async (path: string, overwrite = false) => {
    setRow(path, { kind: "busy" });
    try {
      const res = await coworkAcceptFile(task.id, path, overwrite);
      if (res.outcome.result === "conflict") {
        setRow(path, { kind: "conflict", message: res.outcome.message });
        return false;
      }
      setRow(path, { kind: "idle" });
      setFiles(res.changeset.files);
      onTaskUpdated(res.changeset.task);
      return true;
    } catch (err) {
      setRow(path, { kind: "error", message: formatIpcError(err) });
      return false;
    }
  };

  const reject = async (path: string) => {
    setRow(path, { kind: "busy" });
    try {
      const cs = await coworkRejectFile(task.id, path);
      setRow(path, { kind: "idle" });
      setFiles(cs.files);
      onTaskUpdated(cs.task);
    } catch (err) {
      setRow(path, { kind: "error", message: formatIpcError(err) });
    }
  };

  const clearDiscard = (path: string) => {
    const timer = discardTimers.current.get(path);
    if (timer !== undefined) clearTimeout(timer);
    discardTimers.current.delete(path);
    setDiscarding((prev) => {
      const next = { ...prev };
      delete next[path];
      return next;
    });
  };

  const scheduleDiscard = (path: string) => {
    setDiscarding((prev) => ({ ...prev, [path]: true }));
    discardTimers.current.set(
      path,
      setTimeout(() => {
        clearDiscard(path);
        void reject(path);
      }, DISCARD_UNDO_MS)
    );
  };

  // Switching task or closing the panel cancels pending discards: the file stays for
  // review, which loses nothing (firing them would write into another task's list).
  useEffect(() => {
    const timers = discardTimers.current;
    return () => {
      for (const t of timers.values()) clearTimeout(t);
      timers.clear();
      setDiscarding({});
    };
  }, [task.id]);

  const acceptAll = async () => {
    setBulk(true);
    // one at a time: a conflict stops only that file; files waiting to be discarded are skipped
    for (const f of files ?? []) {
      if (discarding[f.path]) continue;
      await accept(f.path);
    }
    setBulk(false);
  };

  const rejectAll = async () => {
    const ok = await confirmDialog({
      title: `Discard all ${files?.length ?? 0} changes?`,
      message: "The sandbox copy goes back to how it was. This can't be undone.",
      confirmLabel: "Discard all",
      danger: true,
    });
    if (!ok) return;
    for (const path of discardTimers.current.keys()) clearDiscard(path);
    setBulk(true);
    for (const f of files ?? []) {
      await reject(f.path);
    }
    setBulk(false);
  };

  if (!task.sandbox) return null;

  const outputs = (files ?? []).filter((f) => f.kind === "added" && OUTPUT_EXT.test(f.path));
  const log = task.review_log ?? [];
  const applied = log.filter((e) => e.action !== "rejected").length;
  const discarded = log.length - applied;
  const totals = (files ?? []).reduce(
    (acc, f) => ({ added: acc.added + f.added, removed: acc.removed + f.removed }),
    { added: 0, removed: 0 }
  );

  return (
    <section className="cwc" aria-label="Sandbox changes">
      <header className="cwc-head">
        <button
          type="button"
          className="cwc-title-btn"
          onClick={() => setExpanded((v) => !v)}
          aria-expanded={expanded}
        >
          <Icon name={expanded ? "chevron-down" : "chevron-right"} size={13} />
          <span className="cwc-title">
            {live ? "Changes so far" : "Changes to review"}
          </span>
          {files && files.length > 0 ? (
            <span className="cwc-count">
              {files.length} {files.length === 1 ? "file" : "files"}
              <span className="diff-add">+{totals.added}</span>
              <span className="diff-del">−{totals.removed}</span>
            </span>
          ) : (
            <span className="cwc-count">
              {files === null ? "…" : log.length > 0 ? "all reviewed" : "none yet"}
            </span>
          )}
        </button>
        <div className="cwc-actions">
          <button
            type="button"
            className="cwc-icon"
            onClick={() => void openLocalFile(task.sandbox!.work_dir).catch(() => undefined)}
            title={`Open the sandbox copy: ${task.sandbox.work_dir}`}
            aria-label="Open sandbox folder"
          >
            <Icon name="folder" size={13} />
          </button>
          <button
            type="button"
            className="cwc-icon"
            onClick={() => void load()}
            title="Refresh"
            aria-label="Refresh changes"
          >
            <Icon name="refresh" size={13} />
          </button>
          {!live && files && files.length > 0 && (
            <>
              <button type="button" className="cw-ghost-btn" disabled={bulk} onClick={() => void rejectAll()}>
                Discard all
              </button>
              <button
                type="button"
                className="cw-primary-btn"
                disabled={bulk}
                onClick={() => void acceptAll()}
              >
                <Icon name="check" size={13} /> Apply all
              </button>
            </>
          )}
        </div>
      </header>
      {!live && expanded && (
        <p className="cwc-sub">
          Nothing reaches your project until you apply it.
          {log.length > 0 && (
            <>
              {" "}
              {applied} applied · {discarded} discarded.
            </>
          )}
        </p>
      )}

      {error && (
        <div className="cwc-note is-error" role="alert">
          {error}
        </div>
      )}

      {expanded && outputs.length > 0 && (
        <div className="cwc-outputs" aria-label="Outputs">
          <span className="cwc-outputs-label">Outputs</span>
          {outputs.map((f) => (
            <button
              key={f.path}
              type="button"
              className="cwc-output"
              onClick={() =>
                void openLocalFile(`${task.sandbox!.work_dir}/${f.path}`).catch(() => undefined)
              }
              title={`Open ${f.path} (sandbox copy)`}
            >
              <Icon name="external-link" size={12} />
              {f.path.split(/[\\/]/).pop()}
            </button>
          ))}
        </div>
      )}

      {!expanded ? null : files === null ? (
        <div className="cwc-empty">Loading changes…</div>
      ) : files.length === 0 ? (
        <div className="cwc-empty">
          {live
            ? "No file changes yet."
            : log.length > 0
              ? "Everything is reviewed."
              : "The agent didn't change any files."}
        </div>
      ) : (
        <ul className="cwc-list">
          {files.map((f) => {
            const state = rows[f.path] ?? { kind: "idle" };
            const busy = state.kind === "busy" || bulk;
            const isOpen = open[f.path] ?? false;
            const isDiscarding = Boolean(discarding[f.path]);
            return (
              <li key={f.path} className={`cwc-file is-${f.kind}`}>
                <div className="cwc-row">
                  <button
                    type="button"
                    className="cwc-row-main"
                    onClick={() => setOpen((p) => ({ ...p, [f.path]: !isOpen }))}
                    aria-expanded={isOpen}
                  >
                    <Icon name={isOpen ? "chevron-down" : "chevron-right"} size={12} />
                    <span className={`cwc-kind is-${f.kind}`}>{KIND_LABEL[f.kind]}</span>
                    <code className="cwc-path">{f.path}</code>
                    {task.user_edited?.includes(f.path) && (
                      <span className="cf-you" title="You edited this file in the Files tab">
                        edited by you
                      </span>
                    )}
                    {f.binary ? (
                      <span className="cwc-muted">binary</span>
                    ) : (
                      <>
                        <span className="diff-add">+{f.added}</span>
                        <span className="diff-del">−{f.removed}</span>
                      </>
                    )}
                  </button>
                  {!live && isDiscarding && (
                  <div className="cwc-row-actions">
                    <span className="cwc-muted" role="status">
                      Discarding…
                    </span>
                    <button
                      type="button"
                      className="cwc-row-btn is-primary"
                      autoFocus
                      onClick={() => clearDiscard(f.path)}
                      title="Keep this change for review"
                    >
                      Undo
                    </button>
                  </div>
                  )}
                  {!live && !isDiscarding && (
                  <div className="cwc-row-actions">
                    <button
                      type="button"
                      className="cwc-row-btn"
                      disabled={busy}
                      onClick={() => scheduleDiscard(f.path)}
                      title="Throw this change away (you can undo for a few seconds)"
                    >
                      Discard
                    </button>
                    <button
                      type="button"
                      className="cwc-row-btn is-primary"
                      disabled={busy}
                      onClick={() => void accept(f.path)}
                      title="Write this change into your project"
                    >
                      {state.kind === "busy" ? "…" : "Apply"}
                    </button>
                  </div>
                  )}
                </div>

                {state.kind === "conflict" && (
                  <div className="cwc-note is-warn" role="alert">
                    <span>
                      <strong>{f.path}</strong> changed in your project since the agent
                      started, so the change doesn't apply cleanly. Nothing was written.
                    </span>
                    <button
                      type="button"
                      className="btn"
                      disabled={busy}
                      onClick={async () => {
                        const ok = await confirmDialog({
                          title: `Replace ${f.path} in your project?`,
                          message:
                            "Your project's version is replaced with the sandbox version. Your edits to it will be lost.",
                          confirmLabel: "Overwrite",
                          danger: true,
                        });
                        if (ok) void accept(f.path, true);
                      }}
                    >
                      Overwrite with sandbox version
                    </button>
                  </div>
                )}
                {state.kind === "error" && (
                  <div className="cwc-note is-error" role="alert">
                    {state.message}
                  </div>
                )}

                {isOpen &&
                  (f.binary ? (
                    <div className="cwc-empty">Binary file: no preview.</div>
                  ) : (
                    <>
                      <HunkPicker
                        taskId={task.id}
                        path={f.path}
                        diff={f.diff}
                        enabled={!live && !f.binary && !busy}
                        onApplied={(changeset) => {
                          setFiles(changeset.files);
                          onTaskUpdated(changeset.task);
                        }}
                        onConflict={(message) => setRow(f.path, { kind: "conflict", message })}
                        fallback={
                          <DiffPreview
                            code={f.diff.replace(
                              /^(diff --git |index |new file mode |deleted file mode |similarity ).*\n/gm,
                              ""
                            )}
                          />
                        }
                      />
                      {f.truncated && (
                        <div className="cwc-muted cwc-pad">
                          Preview cut short; Apply uses the full change.
                        </div>
                      )}
                    </>
                  ))}
              </li>
            );
          })}
        </ul>
      )}
    </section>
  );
}
