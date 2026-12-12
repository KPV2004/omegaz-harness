import { createContext, useContext, useEffect, useMemo, useState } from "react";
import { applyPatch, formatIpcError } from "../ipc";
import type { PatchReport } from "../types";
import { Icon } from "./Icon";

/** Where proposed diffs get applied. Provided by ChatView; absent = no Apply button. */
export const PatchContext = createContext<{ workspace: string | null; isTauri: boolean }>({
  workspace: null,
  isTauri: false,
});

/** True while the message containing the diff is still streaming in. */
export const StreamingContext = createContext(false);

/** A fenced block is a usable patch if it has file headers and at least one hunk. */
export function looksLikeUnifiedDiff(code: string): boolean {
  return /^(---|\+\+\+) /m.test(code) && /^@@ /m.test(code);
}

type State =
  | { kind: "checking" }
  | { kind: "ready"; report: PatchReport }
  | { kind: "conflict"; report: PatchReport }
  | { kind: "working" }
  | { kind: "applied"; report: PatchReport }
  | { kind: "reverted" }
  | { kind: "error"; message: string };

/**
 * A diff the model proposed: colored preview, file stats, and Apply / Undo.
 * Nothing is written until the user clicks Apply; the patch is checked first and
 * applied all-or-nothing (git apply).
 */
export function DiffBlock({ code }: { code: string }) {
  const { workspace, isTauri } = useContext(PatchContext);
  const streaming = useContext(StreamingContext);
  const canApply = isTauri && Boolean(workspace);
  const [state, setState] = useState<State>({ kind: "checking" });

  // dry-run once the diff has fully arrived, to show files and whether it applies cleanly
  useEffect(() => {
    if (!canApply || streaming || !workspace) return;
    let cancelled = false;
    setState({ kind: "checking" });
    applyPatch(workspace, code, "check")
      .then((report) => {
        if (!cancelled) setState({ kind: report.ok ? "ready" : "conflict", report });
      })
      .catch((err) => {
        if (!cancelled) setState({ kind: "error", message: formatIpcError(err) });
      });
    return () => {
      cancelled = true;
    };
  }, [canApply, streaming, workspace, code]);

  const run = async (mode: "apply" | "revert") => {
    if (!workspace) return;
    setState({ kind: "working" });
    try {
      const report = await applyPatch(workspace, code, mode);
      if (!report.ok) {
        setState({ kind: "conflict", report });
      } else {
        setState(mode === "apply" ? { kind: "applied", report } : { kind: "reverted" });
      }
    } catch (err) {
      setState({ kind: "error", message: formatIpcError(err) });
    }
  };

  const report =
    state.kind === "ready" || state.kind === "conflict" || state.kind === "applied"
      ? state.report
      : null;
  const totals = report?.files.reduce(
    (acc, f) => ({ added: acc.added + f.added, removed: acc.removed + f.removed }),
    { added: 0, removed: 0 }
  );

  return (
    <div className={`diff-block is-${state.kind}`}>
      <div className="diff-header">
        <div className="diff-title">
          <span className="diff-label">Proposed change</span>
          {report && totals && (
            <span className="diff-stats">
              {report.files.length} {report.files.length === 1 ? "file" : "files"}
              <span className="diff-add">+{totals.added}</span>
              <span className="diff-del">−{totals.removed}</span>
            </span>
          )}
        </div>
        <div className="diff-actions">
          <CopyButton text={code} />
          {canApply && !streaming && <ApplyControls state={state} onRun={run} />}
        </div>
      </div>

      {report && (
        <ul className="diff-files">
          {report.files.map((f) => (
            <li key={f.path}>
              <code>{f.path}</code>
              <span className="diff-add">+{f.added}</span>
              <span className="diff-del">−{f.removed}</span>
            </li>
          ))}
        </ul>
      )}

      <DiffPreview code={code} />

      {!canApply && isTauri && !streaming && (
        <div className="diff-note">Set a workspace folder above the chat to apply this change.</div>
      )}
      {state.kind === "conflict" && (
        <div className="diff-note is-error" role="alert">
          <strong>This diff doesn't match the current files.</strong> Nothing was changed.
          <pre>{state.report.message || "git apply rejected the patch"}</pre>
          Ask the model to regenerate the diff against the latest file contents.
        </div>
      )}
      {state.kind === "error" && (
        <div className="diff-note is-error" role="alert">
          {state.message}
        </div>
      )}
      {state.kind === "applied" && (
        <div className="diff-note is-ok" role="status">
          Applied to {state.report.files.map((f) => f.path).join(", ")}
        </div>
      )}
      {state.kind === "reverted" && (
        <div className="diff-note" role="status">
          Change undone. The files are back to how they were.
        </div>
      )}
    </div>
  );
}

function ApplyControls({
  state,
  onRun,
}: {
  state: State;
  onRun: (mode: "apply" | "revert") => void;
}) {
  switch (state.kind) {
    case "checking":
      return <span className="diff-status">Checking…</span>;
    case "working":
      return <span className="diff-status">Working…</span>;
    case "ready":
    case "reverted":
      return (
        <button type="button" className="btn btn-primary" onClick={() => onRun("apply")}>
          <Icon name="check" size={13} /> Apply
        </button>
      );
    case "applied":
      return (
        <button type="button" className="btn" onClick={() => onRun("revert")}>
          Undo
        </button>
      );
    case "conflict":
      return <span className="diff-status is-error">Doesn't apply</span>;
    case "error":
      return null;
  }
}

function CopyButton({ text }: { text: string }) {
  const [copied, setCopied] = useState(false);
  return (
    <button
      type="button"
      className="icon-btn"
      onClick={() => {
        void navigator.clipboard.writeText(text).then(() => {
          setCopied(true);
          window.setTimeout(() => setCopied(false), 1500);
        });
      }}
    >
      {copied ? "Copied" : "Copy patch"}
    </button>
  );
}

/** Line-colored unified diff */
export function DiffPreview({ code }: { code: string }) {
  const lines = useMemo(() => code.replace(/\n$/, "").split("\n"), [code]);
  return (
    <pre className="diff-pre">
      {lines.map((line, i) => {
        const kind = line.startsWith("+++") || line.startsWith("---")
          ? "file"
          : line.startsWith("@@")
            ? "hunk"
            : line.startsWith("+")
              ? "add"
              : line.startsWith("-")
                ? "del"
                : "ctx";
        return (
          <span key={i} className={`diff-line is-${kind}`}>
            {line || " "}
            {"\n"}
          </span>
        );
      })}
    </pre>
  );
}
