import { useState } from "react";
import {
  formatIpcError,
  modSetEnabled,
  modSetToolTrust,
  modUninstall,
  modUnlink,
  openExternalUrl,
} from "../ipc";
import type { ManagedModDto, ManagedModsDto } from "../types";
import { Icon } from "./Icon";

interface ModManagerProps {
  data: ManagedModsDto | null;
  loadError: string | null;
  busySource: string | null;
  onChanged: () => void;
  onUpdate: (source: string, gitRef?: string) => void;
}

export function ModManager({ data, loadError, busySource, onChanged, onUpdate }: ModManagerProps) {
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

      {data.mods.length === 0 && (
        <div className="mods-empty">
          No mods installed. Find one in Browse, or link a local folder with{" "}
          <code>omegaz mod link &lt;path&gt;</code>.
        </div>
      )}

      {data.mods.map((m) => (
        <ManagedModCard
          key={m.id}
          mod={m}
          profiles={data.profiles}
          allProfiles={allProfiles}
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
          onUninstall={() => {
            if (window.confirm(`Uninstall ${m.id}? Its files in the mod store will be deleted.`)) {
              void run(m.id, () => modUninstall(m.id));
            }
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

  return (
    <article className={`market-card ${m.enabled ? "" : "is-disabled"}`}>
      <header className="market-card-head">
        <div className="market-card-title">
          <div className="card-title-row">
            <span className="market-mod-name">{m.name}</span>
            <span className="pill">v{m.version}</span>
            <span className="pill is-muted">{m.source}</span>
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
                  {p.strict && <Icon name="lock" size={11} label="privacy strict" />}
                </button>
              );
            })}
          </div>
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
                  <label className="managed-trust" title="Run without asking each time">
                    <input
                      type="checkbox"
                      checked={t.trusted}
                      disabled={pending}
                      onChange={(e) => onToggleTrust(t.name, e.target.checked)}
                    />
                    Always allow
                  </label>
                ) : (
                  <span className="pill is-muted">
                    {t.require_approval ? "asks first" : "auto-approved"}
                  </span>
                )}
              </li>
            ))}
          </ul>
        </div>
      )}

      {m.warnings.map((w) => (
        <div key={w} className="market-row-muted is-warn">
          {w}
        </div>
      ))}

      {(m.source === "github" || m.source === "link") && (
        <div className="managed-actions">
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
