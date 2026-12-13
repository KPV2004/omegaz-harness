import { useEffect, useState } from "react";
import { formatIpcError, pickWorkspaceFolder, resolveWorkspace } from "../ipc";
import { Icon } from "./Icon";
import { useFloatingMenu } from "./useFloatingMenu";

const RECENT_WORKSPACES_KEY = "omegaz.recentWorkspaces";
const MAX_RECENT_WORKSPACES = 5;

function folderBasename(dir: string): string {
  const trimmed = dir.replace(/\/+$/, "");
  if (!trimmed) return "/";
  const parts = trimmed.split(/[\\/]/).filter(Boolean);
  return parts[parts.length - 1] || trimmed;
}

function isTooBroadFolder(dir: string): boolean {
  const normalized = dir.trim().replace(/[\\/]+$/, "");
  if (!normalized || normalized === "/" || normalized === "~") return true;
  if (/^[A-Za-z]:$/.test(normalized)) return true;
  if (/^\/(Users|home|Volumes|mnt|media|opt|var|tmp|etc|usr|System|Library)$/i.test(normalized)) {
    return true;
  }
  return false;
}

function loadRecentWorkspaces(): string[] {
  try {
    const raw = window.localStorage.getItem(RECENT_WORKSPACES_KEY);
    if (!raw) return [];
    const parsed: unknown = JSON.parse(raw);
    if (!Array.isArray(parsed)) return [];
    const filtered = parsed
      .filter((x): x is string => typeof x === "string" && x.trim().length > 0)
      .filter((x) => !isTooBroadFolder(x))
      .slice(0, MAX_RECENT_WORKSPACES);
    if (filtered.length !== parsed.length) {
      window.localStorage.setItem(RECENT_WORKSPACES_KEY, JSON.stringify(filtered));
    }
    return filtered;
  } catch {
    return [];
  }
}

function saveRecentWorkspace(path: string, current: string[]): string[] {
  const trimmed = path.trim();
  if (!trimmed || isTooBroadFolder(trimmed)) return current;
  const next = [trimmed, ...current.filter((p) => p !== trimmed)].slice(0, MAX_RECENT_WORKSPACES);
  try {
    window.localStorage.setItem(RECENT_WORKSPACES_KEY, JSON.stringify(next));
  } catch {
    // Ignore storage quota / private mode errors
  }
  return next;
}

interface WorkspacePickerProps {
  value: string | null;
  disabled?: boolean;
  isTauri: boolean;
  onChange: (path: string | null) => void;
}

/**
 * Project folder for the chat. Uses the native OS folder picker + shared recent
 * folders list (same experience as Cowork) so users never have to type paths.
 */
export function WorkspacePicker({ value, disabled, isTauri, onChange }: WorkspacePickerProps) {
  const { open, setOpen, containerRef, triggerRef, menuRef, menuStyle, renderMenu } =
    useFloatingMenu({ minWidth: 300, maxHeight: 320 });
  const [recentWorkspaces, setRecentWorkspaces] = useState<string[]>(() => loadRecentWorkspaces());
  const [error, setError] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);

  useEffect(() => {
    if (!open) return;
    setError(null);
    setRecentWorkspaces(loadRecentWorkspaces());
  }, [open]);

  const applyFolder = async (rawPath: string) => {
    setBusy(true);
    setError(null);
    try {
      const resolved = await resolveWorkspace(rawPath);
      setRecentWorkspaces((prev) => saveRecentWorkspace(resolved, prev));
      onChange(resolved);
      setOpen(false);
    } catch (err) {
      setError(formatIpcError(err));
    } finally {
      setBusy(false);
    }
  };

  const handlePickFolder = async () => {
    if (!isTauri || busy) return;
    setError(null);
    try {
      const picked = await pickWorkspaceFolder();
      if (picked) {
        await applyFolder(picked);
      }
    } catch (err) {
      setError(formatIpcError(err));
    }
  };

  const name = value ? folderBasename(value) : null;

  return (
    <div className="provider-picker workspace-picker" ref={containerRef}>
      <button
        ref={triggerRef}
        type="button"
        className={`provider-trigger ${open ? "is-open" : ""} ${value ? "" : "is-empty"}`}
        disabled={disabled || !isTauri}
        onClick={() => setOpen((prev) => !prev)}
        aria-haspopup="menu"
        aria-expanded={open}
        title={value ? `Workspace: ${value}` : "Choose a workspace folder"}
      >
        <Icon name="folder" size={13} />
        <span className="provider-trigger-label">{name ?? "Choose folder"}</span>
        <span className="provider-chevron" aria-hidden="true">
          <Icon name="chevron-down" size={12} />
        </span>
      </button>

      {renderMenu(
        <div
          ref={menuRef}
          className="cw-popover"
          role="menu"
          aria-label="Workspace folder"
          style={menuStyle ?? undefined}
        >
          <button
            type="button"
            className="cw-popover-item is-primary"
            disabled={busy}
            onClick={() => void handlePickFolder()}
          >
            <Icon name="folder" size={14} />
            <span>{busy ? "Checking folder…" : "Choose Folder…"}</span>
          </button>

          {error && <div className="workspace-error" style={{ padding: "6px 10px" }}>{error}</div>}

          {recentWorkspaces.length > 0 && (
            <div className="cw-popover-section">
              <div className="cw-popover-heading">Recent folders</div>
              {recentWorkspaces.map((dir) => {
                const selected = value === dir;
                return (
                  <button
                    key={dir}
                    type="button"
                    className={`cw-popover-item ${selected ? "is-active" : ""}`}
                    disabled={busy}
                    onClick={() => void applyFolder(dir)}
                  >
                    <span className="cw-popover-item-text">
                      <span className="cw-popover-item-name">{folderBasename(dir)}</span>
                      <span className="cw-popover-item-path">{dir}</span>
                    </span>
                    {selected && <Icon name="check" size={13} />}
                  </button>
                );
              })}
            </div>
          )}

          {value && (
            <div className="cw-popover-section">
              <button
                type="button"
                className="cw-popover-item"
                disabled={busy}
                onClick={() => {
                  onChange(null);
                  setOpen(false);
                }}
              >
                <Icon name="x" size={13} />
                <span>Clear workspace</span>
              </button>
            </div>
          )}
        </div>
      )}
    </div>
  );
}
