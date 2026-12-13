import { useEffect, useState, type ReactNode } from "react";
import { coworkAcceptHunks, coworkFileHunks, formatIpcError } from "../ipc";
import type { CoworkChangeset, DiffHunk } from "../types";
import { DiffPreview } from "./DiffBlock";
import { Icon } from "./Icon";

interface Props {
  taskId: string;
  path: string;
  /** the file's current diff: hunks reload when it changes */
  diff: string;
  /** applying is possible (review, text file, nothing else in progress) */
  enabled: boolean;
  onApplied: (changeset: CoworkChangeset) => void;
  onConflict: (message: string) => void;
  /** shown for files with one hunk (or none): the plain diff */
  fallback: ReactNode;
}

/**
 * A changed file split into its hunks, each with "Apply this part": take some of the
 * agent's edits to a file and leave the rest in review.
 */
export function HunkPicker({ taskId, path, diff, enabled, onApplied, onConflict, fallback }: Props) {
  const [hunks, setHunks] = useState<DiffHunk[] | null>(null);
  const [busy, setBusy] = useState<number | null>(null);
  const [error, setError] = useState<string | null>(null);

  useEffect(() => {
    if (!enabled) {
      setHunks(null);
      return;
    }
    let cancelled = false;
    coworkFileHunks(taskId, path)
      .then((h) => !cancelled && setHunks(h))
      .catch(() => !cancelled && setHunks(null));
    return () => {
      cancelled = true;
    };
  }, [taskId, path, diff, enabled]);

  if (!hunks || hunks.length < 2) return <>{fallback}</>;

  const apply = async (index: number) => {
    setBusy(index);
    setError(null);
    try {
      const res = await coworkAcceptHunks(taskId, path, [index]);
      if (res.outcome.result === "conflict") {
        onConflict(res.outcome.message);
      } else {
        onApplied(res.changeset);
      }
    } catch (e) {
      setError(formatIpcError(e));
    } finally {
      setBusy(null);
    }
  };

  return (
    <div className="cwc-hunks">
      <p className="cwc-hunks-note">
        {hunks.length} separate changes in this file. Apply them one at a time, or the whole file
        with Apply above.
      </p>
      {error && (
        <div className="cwc-note is-error" role="alert">
          {error}
        </div>
      )}
      {hunks.map((h) => (
        <div key={`${h.index}-${h.header}`} className="cwc-hunk">
          <div className="cwc-hunk-head">
            <span className="cwc-hunk-title">
              Change {h.index + 1} of {hunks.length}
              <span className="diff-add">+{h.added}</span>
              <span className="diff-del">−{h.removed}</span>
            </span>
            <button
              type="button"
              className="cwc-row-btn is-primary"
              onClick={() => void apply(h.index)}
              disabled={busy !== null}
              title="Write only this part into your project"
            >
              <Icon name="check" size={11} />
              {busy === h.index ? "Applying…" : "Apply this part"}
            </button>
          </div>
          <DiffPreview code={h.text} />
        </div>
      ))}
    </div>
  );
}
