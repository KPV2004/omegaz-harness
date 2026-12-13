import {
  useCallback,
  useEffect,
  useRef,
  useState,
  type ReactNode,
} from "react";
import { useDialogFocus } from "./useDialogFocus";

interface SettingsModalProps {
  isOpen: boolean;
  onClose: () => void;
  /** unsaved edits inside: closing asks first instead of silently dropping them */
  hasUnsavedChanges?: boolean;
  /** bump to ask the dialog to close through the unsaved-changes guard (e.g. ⌘,) */
  closeRequest?: number;
  title?: string;
  children: ReactNode;
}

/** Esc inside a field ends the edit (blur), it doesn't close the whole dialog. */
function isEditingField(el: EventTarget | null): el is HTMLElement {
  if (!(el instanceof HTMLElement)) return false;
  if (el.tagName === "TEXTAREA" || el.tagName === "SELECT" || el.isContentEditable) return true;
  if (el.tagName !== "INPUT") return false;
  const type = (el as HTMLInputElement).type;
  return !["button", "checkbox", "radio", "range", "submit", "reset", "color", "file"].includes(type);
}

export function SettingsModal({
  isOpen,
  onClose,
  hasUnsavedChanges = false,
  closeRequest = 0,
  title = "Settings",
  children,
}: SettingsModalProps) {
  const dialogRef = useRef<HTMLDivElement>(null);
  const keepEditingRef = useRef<HTMLButtonElement>(null);
  const [confirmingClose, setConfirmingClose] = useState(false);

  const requestClose = useCallback(() => {
    if (hasUnsavedChanges) {
      setConfirmingClose(true);
      return;
    }
    onClose();
  }, [hasUnsavedChanges, onClose]);

  // focus moves into the dialog on open and back to whatever opened it on close
  const trapTab = useDialogFocus(dialogRef, isOpen);
  useEffect(() => {
    if (!isOpen) setConfirmingClose(false);
  }, [isOpen]);

  useEffect(() => {
    if (confirmingClose) keepEditingRef.current?.focus();
  }, [confirmingClose]);

  const lastCloseRequest = useRef(closeRequest);
  useEffect(() => {
    if (closeRequest === lastCloseRequest.current) return;
    lastCloseRequest.current = closeRequest;
    if (isOpen) requestClose();
  }, [closeRequest, isOpen, requestClose]);

  useEffect(() => {
    if (!isOpen) return;
    const handleKeyDown = (event: KeyboardEvent) => {
      // pickers and inner widgets that handled Esc themselves win
      if (event.key !== "Escape" || event.defaultPrevented) return;
      event.preventDefault();
      if (confirmingClose) {
        setConfirmingClose(false);
        return;
      }
      if (isEditingField(event.target)) {
        event.target.blur();
        dialogRef.current?.focus({ preventScroll: true });
        return;
      }
      requestClose();
    };
    window.addEventListener("keydown", handleKeyDown);
    return () => window.removeEventListener("keydown", handleKeyDown);
  }, [isOpen, confirmingClose, requestClose]);

  if (!isOpen) return null;

  return (
    <div
      className="modal-backdrop"
      onClick={(event) => {
        if (event.target === event.currentTarget) {
          requestClose();
        }
      }}
    >
      <div
        ref={dialogRef}
        className="modal-dialog settings-modal"
        role="dialog"
        aria-modal="true"
        aria-labelledby="settings-modal-title"
        tabIndex={-1}
        onKeyDown={trapTab}
      >
        <div className="modal-header">
          <h2 id="settings-modal-title" className="modal-title">
            {title}
          </h2>
          <button
            type="button"
            className="modal-close-btn"
            onClick={requestClose}
            aria-label="Close settings"
            title="Close (Esc)"
          >
            <svg
              width="15"
              height="15"
              viewBox="0 0 16 16"
              fill="none"
              stroke="currentColor"
              strokeWidth="1.6"
              strokeLinecap="round"
              aria-hidden="true"
            >
              <path d="M4 4l8 8M12 4l-8 8" />
            </svg>
          </button>
        </div>

        {confirmingClose && (
          <div className="settings-close-confirm" role="alertdialog" aria-labelledby="settings-close-confirm-text">
            <span id="settings-close-confirm-text">
              You have unsaved changes. Close and lose them?
            </span>
            <button
              ref={keepEditingRef}
              type="button"
              className="btn"
              onClick={() => setConfirmingClose(false)}
            >
              Keep editing
            </button>
            <button type="button" className="btn btn-danger" onClick={onClose}>
              Discard &amp; close
            </button>
          </div>
        )}

        <div className="modal-body">{children}</div>
      </div>
    </div>
  );
}
