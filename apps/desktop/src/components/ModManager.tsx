import { useState } from "react";
import { confirmDialog } from "./ConfirmDialog";
import {
  formatIpcError,
  modLink,
  modSetEnabled,
  modSetToolAsk,
  modSetToolTrust,
  modUninstall,
  modUnlink,
  openExternalUrl,
  pickWorkspaceFolder,
} from "../ipc";
import type { ManagedModDto, ManagedModsDto, ModSummaryDto } from "../types";
import { Icon } from "./Icon";
import { ModPanelFrame } from "./ModPanelFrame";

interface ModManagerProps {
  data: ManagedModsDto | null;
  loadError: string | null;
  busySource: string | null;
  /** enabled mods as Chat sees them: prompt preview and UI panel */
  summaries: ModSummaryDto[];
  /** the mod active in Chat (by name) */
  activeInChat: string | null;
  onUseInChat: (modName: string) => void;
  onChanged: () => void;
  onUpdate: (source: string, gitRef?: string) => void;
}

export function ModManager({
  data,
  loadError,
  busySource,
  summaries,
  activeInChat,
  onUseInChat,
  onChanged,
  onUpdate,
}: ModManagerProps) {
  const [linking, setLinking] = useState(false);
  const [pendingId, setPendingId] = useState<string | null>(null);
  const [actionError, setActionError] = useState<string | null>(null);

  const run = async (id: string, action: () => Promise<unknown>) => {
    setPendingId(id);
    setActionError(null);
    try {
      await action();
      onChanged();
    } catch (err) {
      setActionError(formatIpcError(err));
    } finally {
      setPendingId(null);
    }
  };

  const linkFolder = async () => {
    setActionError(null);
    setLinking(true);
    try {
      const path = await pickWorkspaceFolder();
      if (!path) return;
      await modLink(path);
      onChanged();
    } catch (err) {
      setActionError(formatIpcError(err));
    } finally {
      setLinking(false);
    }
  };

  const linkButton = (
    <button type="button" className="btn" onClick={() => void linkFolder()} disabled={linking}>
      <Icon name="folder" size={13} /> {linking ? "Linking…" : "Link a folder…"}
    </button>
  );

  if (loadError) {
    return (
      <div className="install-alert is-error" role="alert">
        {loadError}
      </div>
    );
  }
  if (!data) {
    return <div className="market-row-muted">Loading mods…</div>;
  }

  const allProfiles = data.profiles.map((p) => p.name);

  return (
    <div className="market">
      {actionError && (
        <div className="install-alert is-error" role="alert">
          {actionError}
        </div>
      )}

      {data.mods.length === 0 ? (
        <div className="mods-empty">
          <p>No mods installed. Find one in Browse, or link a mod folder on this computer.</p>
          {linkButton}
        </div>
      ) : (
        <div className="managed-toolbar">
          <span className="card-desc">
            A mod adds instructions, knowledge files and tools to Chat. Turn one on, then pick it
            in the sidebar or with Use in Chat.
          </span>
          {linkButton}
        </div>
      )}

      {data.mods.map((m) => (
        <ManagedModCard
          key={m.id}
          mod={m}
          profiles={data.profiles}
          allProfiles={allProfiles}
          summary={summaries.find((sm) => sm.id === m.id || sm.name === m.name)}
          isActiveInChat={activeInChat !== null && activeInChat === m.name}
          onUseInChat={() => onUseInChat(m.name)}
          pending={pendingId === m.id}
          updating={busySource !== null && busySource === sourceOf(m)}
          onToggleEnabled={() => void run(m.id, () => modSetEnabled(m.id, !m.enabled))}
          onToggleProfile={(name) =>
            void run(m.id, () =>
              modSetEnabled(m.id, m.enabled, nextProfiles(m.profiles, allProfiles, name))
            )
          }
          onToggleTrust={(tool, trusted) =>
            void run(m.id, () => modSetToolTrust(m.id, tool, trusted))
          }
          onToggleAsk={(tool, ask) => void run(m.id, () => modSetToolAsk(m.id, tool, ask))}
          onUninstall={async () => {
            const ok = await confirmDialog({
              title: `Uninstall ${m.id}?`,
              message: "Its files in the mod store will be deleted.",
              confirmLabel: "Uninstall",
              danger: true,
            });
            if (ok) void run(m.id, () => modUninstall(m.id));
          }}
          onUnlink={() => void run(m.id, () => modUnlink(m.id))}
          onUpdate={() => {
            const src = sourceOf(m);
            if (src) onUpdate(src, m.git_ref ?? undefined);
          }}
        />
      ))}

      {data.errors.length > 0 && (
        <section className="card">
          <span className="section-title">Failed to load</span>
          {data.errors.map((e) => (
            <div key={e.path} className="market-row-muted is-error">
              <code>{e.path}</code>: {e.message}
            </div>
          ))}
        </section>
      )}
    </div>
  );
}

interface CardProps {
  mod: ManagedModDto;
  summary?: ModSummaryDto;
  isActiveInChat: boolean;
  onUseInChat: () => void;
  onToggleAsk: (tool: string, ask: boolean) => void;
  profiles: { name: string; strict: boolean }[];
  allProfiles: string[];
  pending: boolean;
  updating: boolean;
  onToggleEnabled: () => void;
  onToggleProfile: (name: string) => void;
  onToggleTrust: (tool: string, trusted: boolean) => void;
  onUninstall: () => void;
  onUnlink: () => void;
  onUpdate: () => void;
}

function ManagedModCard({
  mod: m,
  summary,
  isActiveInChat,
  onUseInChat,
  onToggleAsk,
  profiles,
  allProfiles,
  pending,
  updating,
  onToggleEnabled,
  onToggleProfile,
  onToggleTrust,
  onUninstall,
  onUnlink,
  onUpdate,
}: CardProps) {
  const allowed = (name: string) => m.profiles.length === 0 || m.profiles.includes(name);
  const repoUrl = m.repo ? `https://github.com/${m.repo}` : null;
  const [showPanel, setShowPanel] = useState(false);
  const panelHtml = m.enabled ? summary?.ui_panel_html ?? null : null;
  const lockedProfile = m.profiles.length === 1;

  return (
    <article className={`market-card ${m.enabled ? "" : "is-disabled"}`}>
      <header className="market-card-head">
        <div className="market-card-title">
          <div className="card-title-row">
            <span className="market-mod-name">{m.name}</span>
            <span className="pill">v{m.version}</span>
            <span className="pill is-muted">{m.source}</span>
            {isActiveInChat && <span className="pill is-accent">Active in Chat</span>}
            {m.id !== m.name && <code className="market-mod-path">{m.id}</code>}
          </div>
          {m.description && <p className="card-desc">{m.description}</p>}
          <div className="managed-origin">
            {m.source === "github" && m.repo ? (
              <>
                <button
                  type="button"
                  className="link-btn"
                  onClick={() => repoUrl && void openExternalUrl(repoUrl)}
                >
                  {m.repo}
                  {m.subdir ? `/${m.subdir}` : ""}
                </button>{" "}
                @ <code>{m.commit?.slice(0, 7) ?? "?"}</code>
                {m.git_ref && <span> (ref {m.git_ref})</span>}
              </>
            ) : (
              <code>{m.path}</code>
            )}
          </div>
        </div>
        <button
          type="button"
          role="switch"
          aria-checked={m.enabled}
          aria-label={`${m.enabled ? "Disable" : "Enable"} ${m.name}`}
          className={`toggle-switch ${m.enabled ? "is-on" : ""}`}
          onClick={onToggleEnabled}
          disabled={pending}
        >
          <span className="toggle-switch-thumb" aria-hidden="true" />
        </button>
      </header>

      {profiles.length > 0 && (
        <div className="managed-row">
          <span className="managed-label">Profiles</span>
          <div className="tag-row">
            {profiles.map((p) => {
              const on = allowed(p.name);
              const onlyOne = on && m.profiles.length === 1;
              return (
                <button
                  key={p.name}
                  type="button"
                  className={`profile-chip ${on ? "is-on" : ""}`}
                  aria-pressed={on}
                  disabled={pending || !m.enabled || onlyOne || allProfiles.length <= 1}
                  title={
                    onlyOne
                      ? "At least one profile must stay allowed. Disable the mod instead."
                      : p.strict
                        ? "privacy strict profile"
                        : undefined
                  }
                  onClick={() => onToggleProfile(p.name)}
                >
                  {p.name}
                  {p.strict && (
                    <span className="profile-chip-note">
                      <Icon name="lock" size={11} /> strict
                    </span>
                  )}
                </button>
              );
            })}
          </div>
          {!m.enabled ? (
            <p className="managed-note">Turn the mod on to choose its profiles.</p>
          ) : lockedProfile && allProfiles.length > 1 ? (
            <p className="managed-note">
              At least one profile stays allowed. To stop using the mod everywhere, turn it off.
            </p>
          ) : null}
        </div>
      )}

      {m.tools.length > 0 && (
        <div className="managed-row is-stacked">
          <span className="managed-label">Tools</span>
          <ul className="managed-tools">
            {m.tools.map((t) => (
              <li key={t.name} className="managed-tool">
                <div className="managed-tool-main">
                  <span className="install-tool-name">{t.name}</span>
                  <code className="install-cmd">{t.command}</code>
                </div>
                {m.source === "github" ? (
                  <label className="managed-trust">
                    <input
                      type="checkbox"
                      checked={t.trusted}
                      disabled={pending}
                      onChange={(e) => onToggleTrust(t.name, e.target.checked)}
                    />
                    Always allow
                  </label>
                ) : t.require_approval && !t.asked ? (
                  <span className="pill is-muted" title="The mod's manifest asks first">
                    asks first
                  </span>
                ) : (
                  <span className="managed-ask">
                    {!t.require_approval && <span className="pill is-warn">runs without asking</span>}
                    <label className="managed-trust">
                      <input
                        type="checkbox"
                        checked={t.asked}
                        disabled={pending}
                        onChange={(e) => onToggleAsk(t.name, e.target.checked)}
                      />
                      Ask first
                    </label>
                  </span>
                )}
              </li>
            ))}
          </ul>
          <p className="managed-note">
            {m.source === "github"
              ? "Tools ask before every run unless you tick Always allow. If an update changes a tool's command, Always allow is turned off for it."
              : "This mod comes from a folder on this computer, so its own settings decide which tools run without asking. Tick Ask first to override that."}
          </p>
        </div>
      )}

      {summary && (
        <details className="managed-details">
          <summary>
            What it adds to Chat · {summary.knowledge_count} knowledge{" "}
            {summary.knowledge_count === 1 ? "file" : "files"}
          </summary>
          {summary.tags.length > 0 && (
            <div className="tag-row">
              {summary.tags.map((tag) => (
                <span key={tag} className="pill is-muted">
                  #{tag}
                </span>
              ))}
            </div>
          )}
          <span className="managed-label">Instructions added to the prompt</span>
          <pre className="cag-block">
            {summary.cag_preview.trim().length > 0 ? summary.cag_preview : "(none)"}
          </pre>
        </details>
      )}

      {panelHtml && showPanel && (
        <div className="mod-ui-mount">
          <ModPanelFrame title={summary?.ui_panel_title ?? m.name} html={panelHtml} />
        </div>
      )}

      {m.warnings.map((w) => (
        <div key={w} className="market-row-muted is-warn">
          {w}
        </div>
      ))}

      {(m.source === "github" || m.source === "link" || (m.enabled && summary)) && (
        <div className="managed-actions">
          {m.enabled && summary && !isActiveInChat && (
            <button type="button" className="btn btn-primary" onClick={onUseInChat}>
              Use in Chat
            </button>
          )}
          {panelHtml && (
            <button
              type="button"
              className="btn"
              onClick={() => setShowPanel((v) => !v)}
              aria-expanded={showPanel}
            >
              {showPanel ? "Hide panel" : `Open ${summary?.ui_panel_title ?? "panel"}`}
            </button>
          )}
          {m.source === "github" && (
            <>
              <button type="button" className="btn" onClick={onUpdate} disabled={pending || updating}>
                {updating ? "Checking…" : "Check for update"}
              </button>
              <button type="button" className="btn btn-danger" onClick={onUninstall} disabled={pending}>
                Uninstall
              </button>
            </>
          )}
          {m.source === "link" && (
            <button type="button" className="btn" onClick={onUnlink} disabled={pending}>
              Unlink
            </button>
          )}
        </div>
      )}
    </article>
  );
}

function sourceOf(m: ManagedModDto): string | null {
  if (m.source !== "github" || !m.repo) return null;
  return m.subdir ? `${m.repo}/${m.subdir}` : m.repo;
}

/** Toggle one profile; empty list means "all profiles". */
function nextProfiles(current: string[], all: string[], name: string): string[] {
  const set = new Set(current.length === 0 ? all : current);
  if (set.has(name)) set.delete(name);
  else set.add(name);
  return all.every((p) => set.has(p)) ? [] : all.filter((p) => set.has(p));
}
