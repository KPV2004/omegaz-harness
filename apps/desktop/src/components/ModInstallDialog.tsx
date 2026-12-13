import { useCallback, useEffect, useRef, useState, type ReactNode } from "react";
import { useDialogFocus } from "./useDialogFocus";
import {
  formatIpcError,
  openExternalUrl,
  modInstallCancel,
  modInstallConfirm,
  modInstallPrepare,
} from "../ipc";
import type { InstallPreviewDto } from "../types";
import { Icon } from "./Icon";

interface ProfileOption {
  name: string;
  strict: boolean;
}

type InstallState =
  | { kind: "idle" }
  | { kind: "preparing"; source: string }
  | { kind: "preview"; preview: InstallPreviewDto }
  | { kind: "installing"; preview: InstallPreviewDto }
  | { kind: "error"; source: string; message: string; preview?: InstallPreviewDto };

/**
 * Shared install flow: prepare (git fetch + validate) → preview dialog → confirm.
 * Both the Browse tab and the Installed tab ("Update") start installs through this hook.
 */
export function useModInstaller(
  profiles: ProfileOption[],
  onInstalled: (modId: string) => void
) {
  const [state, setState] = useState<InstallState>({ kind: "idle" });

  const start = useCallback(async (source: string, gitRef?: string) => {
    setState({ kind: "preparing", source });
    try {
      const preview = await modInstallPrepare(source, gitRef);
      setState({ kind: "preview", preview });
    } catch (err) {
      setState({ kind: "error", source, message: formatIpcError(err) });
    }
  }, []);

  const close = useCallback(() => {
    setState((prev) => {
      if ((prev.kind === "preview" || prev.kind === "error") && prev.preview?.token) {
        void modInstallCancel(prev.preview.token);
      }
      return { kind: "idle" };
    });
  }, []);

  const confirm = useCallback(
    async (preview: InstallPreviewDto, selected: string[] | null) => {
      if (!preview.token) return;
      setState({ kind: "installing", preview });
      try {
        await modInstallConfirm(preview.token, selected);
        setState({ kind: "idle" });
        onInstalled(preview.id);
      } catch (err) {
        // the pending install is consumed by confirm; a retry needs a fresh prepare
        setState({
          kind: "error",
          source: preview.source,
          message: formatIpcError(err),
          preview: { ...preview, token: null },
        });
      }
    },
    [onInstalled]
  );

  const busySource = state.kind === "preparing" ? state.source : null;

  const dialog =
    state.kind === "idle" || state.kind === "preparing" ? null : (
      <ModInstallDialog
        state={state}
        profiles={profiles}
        onClose={close}
        onConfirm={confirm}
        onRetry={() => void start(state.kind === "error" ? state.source : "")}
      />
    );

  return { start, busySource, dialog };
}

interface DialogProps {
  state: Exclude<InstallState, { kind: "idle" } | { kind: "preparing" }>;
  profiles: ProfileOption[];
  onClose: () => void;
  onConfirm: (preview: InstallPreviewDto, profiles: string[] | null) => void;
  onRetry: () => void;
}

function ModInstallDialog({ state, profiles, onClose, onConfirm, onRetry }: DialogProps) {
  const preview = state.kind === "error" ? state.preview : state.preview;
  const installing = state.kind === "installing";
  const dialogRef = useRef<HTMLDivElement>(null);
  const trapTab = useDialogFocus(dialogRef, true);
  const changes = preview?.action === "update" ? preview.changes : null;
  const isNewStep = (cmd: string) => Boolean(changes?.new_build_steps.includes(cmd));
  const toolChange = (name: string) =>
    changes?.added_tools.includes(name)
      ? "new"
      : changes?.changed_tools.includes(name)
        ? "changed"
        : null;
  const nothingRisky =
    changes !== null &&
    changes.new_build_steps.length === 0 &&
    changes.added_tools.length === 0 &&
    changes.changed_tools.length === 0;

  const [selected, setSelected] = useState<Set<string>>(() =>
    initialSelection(preview, profiles)
  );
  useEffect(() => {
    setSelected(initialSelection(preview, profiles));
  }, [preview?.id, preview?.commit, profiles]);

  useEffect(() => {
    const onKey = (e: KeyboardEvent) => {
      if (e.key === "Escape" && !installing) {
        e.preventDefault();
        onClose();
      }
    };
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, [installing, onClose]);

  const keepExisting = preview?.suggested_profiles === null;
  const toggle = (name: string) =>
    setSelected((prev) => {
      const next = new Set(prev);
      if (next.has(name)) next.delete(name);
      else next.add(name);
      return next;
    });

  const submit = () => {
    if (!preview) return;
    if (keepExisting) {
      onConfirm(preview, null);
      return;
    }
    // every profile selected → [] means "all profiles", including ones added later
    const all = profiles.length > 0 && profiles.every((p) => selected.has(p.name));
    onConfirm(preview, all ? [] : profiles.filter((p) => selected.has(p.name)).map((p) => p.name));
  };

  const title =
    preview?.action === "update"
      ? `Update ${preview.id}`
      : preview
        ? `Install ${preview.id}`
        : "Install mod";

  return (
    <div
      className="modal-backdrop"
      onClick={(e) => {
        if (e.target === e.currentTarget && !installing) onClose();
      }}
    >
      <div
        ref={dialogRef}
        className="modal-dialog install-modal"
        role="dialog"
        aria-modal="true"
        aria-labelledby="install-modal-title"
        tabIndex={-1}
        onKeyDown={trapTab}
      >
        <div className="modal-header">
          <h2 id="install-modal-title" className="modal-title">
            {title}
          </h2>
          <button
            type="button"
            className="modal-close-btn"
            onClick={onClose}
            disabled={installing}
            aria-label="Close"
            title="Close (Esc)"
          >
            <svg width="15" height="15" viewBox="0 0 16 16" fill="none" stroke="currentColor"
              strokeWidth="1.6" strokeLinecap="round" aria-hidden="true">
              <path d="M4 4l8 8M12 4l-8 8" />
            </svg>
          </button>
        </div>

        <div className="install-body">
          {state.kind === "error" && (
            <div className="install-alert is-error" role="alert">
              <strong>{preview ? "Install failed" : "Could not fetch this mod"}</strong>
              <pre>{state.message}</pre>
            </div>
          )}

          {preview && (
            <>
              <div className="install-head">
                <div className="card-title-row">
                  <span className="install-name">{preview.name}</span>
                  <span className="pill">v{preview.version}</span>
                  <span className="pill is-muted">
                    {preview.action === "update"
                      ? (
                        <>
                          {short(preview.previous_commit)}
                          <Icon name="arrow-right" size={11} />
                          {short(preview.commit)}
                        </>
                      )
                      : preview.action === "up_to_date"
                        ? "up to date"
                        : "new install"}
                  </span>
                </div>
                {preview.description && <p className="card-desc">{preview.description}</p>}
                <div className="install-source">
                  <code>{preview.source}</code> @ <code>{short(preview.commit)}</code>
                </div>
              </div>

              {preview.action === "up_to_date" ? (
                <div className="install-alert is-ok">
                  This commit is already installed. Nothing to change.
                </div>
              ) : (
                <>
                  <div className="install-alert is-warn">
                    Mods are not reviewed. Read the code before installing:{" "}
                    <button
                      type="button"
                      className="link-btn"
                      onClick={() => void openExternalUrl(preview.code_url)}
                    >
                      view source at {short(preview.commit)}
                    </button>
                    {preview.compare_url && (
                      <>
                        {" · "}
                        <button
                          type="button"
                          className="link-btn"
                          onClick={() => void openExternalUrl(preview.compare_url!)}
                        >
                          see what changed since {short(preview.previous_commit)}
                        </button>
                      </>
                    )}
                  </div>
                  {changes && (
                    <div
                      className={`install-alert ${nothingRisky ? "is-ok" : "is-warn"}`}
                      role="status"
                    >
                      {nothingRisky
                        ? "No new build commands and no new or changed tools since the installed version."
                        : "Items marked new or changed below differ from the installed version. Read those first."}
                      {changes.removed_tools.length > 0 && (
                        <> Removed tools: {changes.removed_tools.join(", ")}.</>
                      )}
                    </div>
                  )}
                  {changes && changes.revoked_trust.length > 0 && (
                    <div className="install-alert is-warn" role="status">
                      &ldquo;Always allow&rdquo; will be turned off for{" "}
                      {changes.revoked_trust.join(", ")} because{" "}
                      {changes.revoked_trust.length === 1 ? "its command changed or it was removed" : "their commands changed or they were removed"}
                      . {changes.revoked_trust.length === 1 ? "It" : "They"} will ask again before running.
                    </div>
                  )}

                  <InstallSection
                    label="Build"
                    tone={preview.build_steps.length > 0 ? "danger" : undefined}
                    note={
                      preview.build_steps.length > 0
                        ? "Runs right after you confirm, with your user permissions"
                        : undefined
                    }
                  >
                    {preview.build_steps.length === 0 ? (
                      <span className="install-none">none</span>
                    ) : (
                      preview.build_steps.map((cmd) => (
                        <div key={cmd} className="install-tool">
                          <code className="install-cmd">{cmd}</code>
                          {isNewStep(cmd) && <span className="pill is-warn">new</span>}
                        </div>
                      ))
                    )}
                  </InstallSection>

                  <InstallSection label="Prompt + knowledge">
                    <span>
                      system.md + {preview.knowledge_files}{" "}
                      {preview.knowledge_files === 1 ? "file" : "files"} ·{" "}
                      {(preview.knowledge_bytes / 1024).toFixed(1)} KB
                    </span>
                  </InstallSection>

                  <InstallSection
                    label="Tools"
                    note={
                      preview.tools.length > 0
                        ? "The model can call these; each run asks for your approval"
                        : undefined
                    }
                  >
                    {preview.tools.length === 0 ? (
                      <span className="install-none">none</span>
                    ) : (
                      preview.tools.map((t) => (
                        <div key={t.name} className="install-tool">
                          <span className="install-tool-name">{t.name}</span>
                          <code className="install-cmd">{t.command}</code>
                          {toolChange(t.name) && (
                            <span className="pill is-warn">{toolChange(t.name)}</span>
                          )}
                        </div>
                      ))
                    )}
                  </InstallSection>

                  <InstallSection label="UI panel">
                    {preview.panel_title ? (
                      <span>
                        {preview.panel_title} (isolated: no network access, no access to the rest of
                        omegaZ&apos;s page)
                      </span>
                    ) : (
                      <span className="install-none">none</span>
                    )}
                  </InstallSection>

                  <InstallSection label="Profiles">
                    {keepExisting ? (
                      <span>Keeps the current profile settings</span>
                    ) : profiles.length === 0 ? (
                      <span>All profiles</span>
                    ) : (
                      <div className="install-profiles">
                        {profiles.map((p) => (
                          <label key={p.name} className="install-profile">
                            <input
                              type="checkbox"
                              checked={selected.has(p.name)}
                              onChange={() => toggle(p.name)}
                              disabled={installing}
                            />
                            {p.name}
                            {p.strict && <span className="pill is-muted">privacy strict</span>}
                          </label>
                        ))}
                      </div>
                    )}
                  </InstallSection>

                  {preview.warnings.map((w) => (
                    <div key={w} className="install-alert is-warn">
                      {w}
                    </div>
                  ))}
                </>
              )}
            </>
          )}
        </div>

        <div className="install-footer">
          {state.kind === "error" && (
            <button type="button" className="btn" onClick={onRetry}>
              Try again
            </button>
          )}
          <button type="button" className="btn" onClick={onClose} disabled={installing}>
            {preview?.action === "up_to_date" || state.kind === "error" ? "Close" : "Cancel"}
          </button>
          {preview?.token && state.kind !== "error" && (
            <button
              type="button"
              className="btn btn-primary"
              onClick={submit}
              disabled={installing || (!keepExisting && profiles.length > 0 && selected.size === 0)}
            >
              {installing
                ? preview.build_steps.length > 0
                  ? "Building…"
                  : "Installing…"
                : preview.action === "update"
                  ? "Update"
                  : "Install"}
            </button>
          )}
        </div>
      </div>
    </div>
  );
}

function InstallSection({
  label,
  note,
  tone,
  children,
}: {
  label: string;
  note?: string;
  tone?: "danger";
  children: ReactNode;
}) {
  return (
    <section className={`install-section ${tone === "danger" ? "is-danger" : ""}`}>
      <div className="install-section-label">
        {label}
        {note && <span className="install-section-note">{note}</span>}
      </div>
      <div className="install-section-body">{children}</div>
    </section>
  );
}

function initialSelection(
  preview: InstallPreviewDto | undefined,
  profiles: ProfileOption[]
): Set<string> {
  const suggested = preview?.suggested_profiles;
  if (!suggested || suggested.length === 0) {
    return new Set(profiles.map((p) => p.name));
  }
  return new Set(suggested);
}

function short(commit: string | null | undefined): string {
  return commit ? commit.slice(0, 7) : "?";
}
