import { useEffect, useRef, useState } from "react";
import { createPortal } from "react-dom";
import { useDialogFocus } from "./useDialogFocus";

/**
 * In-app "Are you sure?" dialog.
 *
 * `window.confirm()` can't be used: on macOS, Tauri's WebView (wry's WKWebView UI
 * delegate) doesn't implement JavaScript confirm panels, so `confirm()` returns false
 * at once without showing anything. Every "Delete / Discard / Uninstall…?" silently
 * did nothing. Call `confirmDialog(...)` instead; `<ConfirmHost />` (mounted once in
 * App) shows it.
 */
export interface ConfirmOptions {
  title: string;
  message?: string;
  confirmLabel?: string;
  cancelLabel?: string;
  /** red confirm button; Cancel gets the initial focus */
  danger?: boolean;
}

interface Pending extends ConfirmOptions {
  resolve: (ok: boolean) => void;
}

let show: ((p: Pending) => void) | null = null;

/** Resolves true when the person confirms, false on Cancel / Esc / backdrop. */
export function confirmDialog(options: ConfirmOptions): Promise<boolean> {
  return new Promise((resolve) => {
    if (!show) {
      // no host mounted (shouldn't happen): fail safe, nothing destructive runs
      resolve(false);
      return;
    }
    show({ ...options, resolve });
  });
}

export function ConfirmHost() {
  const [queue, setQueue] = useState<Pending[]>([]);
  const current = queue[0] ?? null;
  const dialogRef = useRef<HTMLDivElement>(null);
  const cancelRef = useRef<HTMLButtonElement>(null);
  const confirmRef = useRef<HTMLButtonElement>(null);
  const trapTab = useDialogFocus(dialogRef, current !== null);

  useEffect(() => {
    show = (p) => setQueue((q) => [...q, p]);
    return () => {
      show = null;
    };
  }, []);

  // the safe choice gets focus for destructive actions
  useEffect(() => {
    if (!current) return;
    (current.danger ? cancelRef : confirmRef).current?.focus();
  }, [current]);

  if (!current) return null;

  const answer = (ok: boolean) => {
    current.resolve(ok);
    setQueue((q) => q.slice(1));
  };

  return createPortal(
    <div
      className="modal-backdrop confirm-backdrop"
      onClick={(e) => {
        if (e.target === e.currentTarget) answer(false);
      }}
    >
      <div
        ref={dialogRef}
        className="modal-dialog confirm-dialog"
        role="alertdialog"
        aria-modal="true"
        aria-labelledby="confirm-title"
        aria-describedby={current.message ? "confirm-message" : undefined}
        tabIndex={-1}
        onKeyDown={(e) => {
          trapTab(e);
          if (e.key === "Escape") {
            e.preventDefault();
            e.stopPropagation();
            answer(false);
          }
        }}
      >
        <h2 id="confirm-title" className="confirm-title">
          {current.title}
        </h2>
        {current.message && (
          <p id="confirm-message" className="confirm-message">
            {current.message}
          </p>
        )}
        <div className="confirm-actions">
          <button ref={cancelRef} type="button" className="btn" onClick={() => answer(false)}>
            {current.cancelLabel ?? "Cancel"}
          </button>
          <button
            ref={confirmRef}
            type="button"
            className={`btn ${current.danger ? "btn-danger" : "btn-primary"}`}
            onClick={() => answer(true)}
          >
            {current.confirmLabel ?? "OK"}
          </button>
        </div>
      </div>
    </div>,
    document.body
  );
}
