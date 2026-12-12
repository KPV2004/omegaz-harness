import { useEffect, useRef, useState } from "react";
import { formatIpcError, resolveWorkspace } from "../ipc";
import { Icon } from "./Icon";
import { useFloatingMenu } from "./useFloatingMenu";

interface WorkspacePickerProps {
  value: string | null;
  disabled?: boolean;
  isTauri: boolean;
  onChange: (path: string | null) => void;
}

/**
 * Project folder for the chat. CLI providers run inside it (so they read the right
 * files) and the model proposes edits as diffs that can be applied here.
 */
export function WorkspacePicker({ value, disabled, isTauri, onChange }: WorkspacePickerProps) {
  const { open, setOpen, containerRef, triggerRef, menuRef, menuStyle, renderMenu } =
    useFloatingMenu({ minWidth: 340, maxHeight: 220 });
  const [draft, setDraft] = useState(value ?? "");
  const [error, setError] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);
  const inputRef = useRef<HTMLInputElement | null>(null);

  useEffect(() => {
    if (!open) return;
    setDraft(value ?? "");
    setError(null);
    const t = window.setTimeout(() => inputRef.current?.select(), 0);
    return () => window.clearTimeout(t);
  }, [open, value]);

  const save = async () => {
    const path = draft.trim();
    if (!path) {
      onChange(null);
      setOpen(false);
      return;
    }
    setBusy(true);
    try {
      onChange(await resolveWorkspace(path));
      setOpen(false);
    } catch (err) {
      setError(formatIpcError(err));
    } finally {
      setBusy(false);
    }
  };

  const name = value ? value.split(/[\\/]/).filter(Boolean).pop() ?? value : null;

  return (
    <div className="provider-picker workspace-picker" ref={containerRef}>
      <button
        ref={triggerRef}
        type="button"
        className={`provider-trigger ${open ? "is-open" : ""} ${value ? "" : "is-empty"}`}
        disabled={disabled || !isTauri}
        onClick={() => setOpen((prev) => !prev)}
        aria-haspopup="dialog"
        aria-expanded={open}
        title={value ? `Workspace: ${value}` : "Set a workspace folder"}
      >
        <Icon name="folder" size={13} />
        <span className="provider-trigger-label">{name ?? "No workspace"}</span>
      </button>

      {renderMenu(
        <div
          ref={menuRef}
          className="provider-menu workspace-menu"
          role="dialog"
          aria-label="Workspace folder"
          style={menuStyle ?? undefined}
        >
          <form
            className="workspace-form"
            onSubmit={(e) => {
              e.preventDefault();
              void save();
            }}
          >
            <label className="workspace-label" htmlFor="workspace-input">
              Workspace folder
            </label>
            <input
              id="workspace-input"
              ref={inputRef}
              className="model-custom-input"
              value={draft}
              onChange={(e) => setDraft(e.target.value)}
              placeholder="~/code/my-project"
              spellCheck={false}
              aria-invalid={Boolean(error)}
            />
            {error && <span className="workspace-error">{error}</span>}
            <p className="workspace-help">
              The AI reads files here and proposes changes as diffs. Nothing is written until
              you click Apply.
            </p>
            <div className="workspace-actions">
              {value && (
                <button
                  type="button"
                  className="icon-btn"
                  onClick={() => {
                    onChange(null);
                    setOpen(false);
                  }}
                >
                  Clear
                </button>
              )}
              <button type="submit" className="btn btn-primary" disabled={busy}>
                {busy ? "Checking…" : "Use folder"}
              </button>
            </div>
          </form>
        </div>
      )}
    </div>
  );
}
