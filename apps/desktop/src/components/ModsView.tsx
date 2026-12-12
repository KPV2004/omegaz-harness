import { useCallback, useEffect, useMemo, useState } from "react";
import { formatIpcError, listManagedMods } from "../ipc";
import type { ManagedModsDto, ModSummaryDto } from "../types";
import { GitModPanel } from "./GitModPanel";
import { ModBrowser } from "./ModBrowser";
import { useModInstaller } from "./ModInstallDialog";
import { ModManager } from "./ModManager";

type ModsTab = "details" | "installed" | "browse";

interface ModsViewProps {
  mods: ModSummaryDto[];
  selectedMod: string | null;
  isTauri: boolean;
  onSelectMod: (modName: string) => void;
  onUseInChat: (modName: string) => void;
  /** reload the app-wide mod list after install / enable / uninstall */
  onModsChanged: () => void;
}

export function ModsView(props: ModsViewProps) {
  const { isTauri, onModsChanged } = props;
  const [tab, setTab] = useState<ModsTab>("details");
  const [managed, setManaged] = useState<ManagedModsDto | null>(null);
  const [managedError, setManagedError] = useState<string | null>(null);
  const [installedVersion, setInstalledVersion] = useState(0);

  const reloadManaged = useCallback(async () => {
    if (!isTauri) return;
    try {
      setManaged(await listManagedMods());
      setManagedError(null);
    } catch (err) {
      setManagedError(formatIpcError(err));
    }
  }, [isTauri]);

  useEffect(() => {
    void reloadManaged();
  }, [reloadManaged]);

  const handleChanged = useCallback(() => {
    void reloadManaged();
    setInstalledVersion((v) => v + 1);
    onModsChanged();
  }, [reloadManaged, onModsChanged]);

  const profileOptions = useMemo(() => managed?.profiles ?? [], [managed]);
  const installer = useModInstaller(profileOptions, handleChanged);
  const installedCount = managed?.mods.length ?? props.mods.length;

  return (
    <div className="mods-view">
      <div className="mods-container">
        <div className="mods-tabs profile-switcher" role="tablist" aria-label="Mods">
          {(
            [
              ["details", "Details"],
              ["installed", `Installed${installedCount ? ` · ${installedCount}` : ""}`],
              ["browse", "Browse"],
            ] as const
          ).map(([id, label]) => (
            <button
              key={id}
              type="button"
              role="tab"
              aria-selected={tab === id}
              className={`profile-pill ${tab === id ? "is-active" : ""}`}
              onClick={() => setTab(id)}
            >
              {label}
            </button>
          ))}
        </div>

        {tab === "details" && <ModDetails {...props} />}
        {tab === "installed" &&
          (isTauri ? (
            <ModManager
              data={managed}
              loadError={managedError}
              busySource={installer.busySource}
              onChanged={handleChanged}
              onUpdate={(src, ref) => void installer.start(src, ref)}
            />
          ) : (
            <div className="mods-empty">Managing mods needs the omegaZ desktop app.</div>
          ))}
        {tab === "browse" && (
          <ModBrowser
            isTauri={isTauri}
            busySource={installer.busySource}
            installedVersion={installedVersion}
            onInstall={(src, ref) => void installer.start(src, ref)}
          />
        )}
      </div>
      {installer.dialog}
    </div>
  );
}

function ModDetails({
  mods,
  selectedMod,
  isTauri,
  onSelectMod,
  onUseInChat,
}: ModsViewProps) {
  const activeMod =
    mods.find((m) => m.name === selectedMod) ?? mods[0] ?? null;

  const [showBuiltinGit, setShowBuiltinGit] = useState(false);

  useEffect(() => {
    setShowBuiltinGit(false);
  }, [activeMod?.name]);

  const hasCustomUi = Boolean(activeMod?.ui_panel_html);
  const customTitle = activeMod?.ui_panel_title ?? activeMod?.name ?? "Mod UI Panel";

  return (
    <>
        {mods.length === 0 ? (
          <div className="mods-empty">
            No mods loaded yet. Initialize <code>~/.omegaz</code> or install a
            mod to inspect its Layer-1 CAG context.
          </div>
        ) : activeMod ? (
          <>
            <section className="card">
              <div className="card-header">
                <div>
                  <div className="card-title-row">
                    <h2 className="card-title">{activeMod.name}</h2>
                    <span className="pill">v{activeMod.version}</span>
                    <span className="pill is-muted">{activeMod.category}</span>
                    <span className="pill is-muted">
                      {activeMod.knowledge_count} knowledge{" "}
                      {activeMod.knowledge_count === 1 ? "file" : "files"}
                    </span>
                  </div>
                  <p className="card-desc">{activeMod.description}</p>
                </div>
                <button
                  type="button"
                  className="btn btn-primary"
                  onClick={() => onUseInChat(activeMod.name)}
                >
                  Use in Chat
                </button>
              </div>

              {activeMod.tags.length > 0 && (
                <div className="tag-row">
                  {activeMod.tags.map((tag) => (
                    <span key={tag} className="pill is-muted">
                      #{tag}
                    </span>
                  ))}
                </div>
              )}

              {mods.length > 1 && (
                <div className="tag-row">
                  {mods.map((m) => (
                    <button
                      key={m.name}
                      type="button"
                      className={`icon-btn ${
                        m.name === activeMod.name ? "btn-primary" : ""
                      }`}
                      onClick={() => onSelectMod(m.name)}
                    >
                      {m.name}
                    </button>
                  ))}
                </div>
              )}
            </section>

            <section className="card">
              <div className="section-header">
                <span className="section-title">Layer-1 CAG Preview</span>
                <span className="pill is-muted">
                  {activeMod.cag_preview.length} chars
                </span>
              </div>
              <pre className="cag-block">
                {activeMod.cag_preview.trim().length > 0
                  ? activeMod.cag_preview
                  : "(empty Layer-1 CAG preview)"}
              </pre>
            </section>
          </>
        ) : null}

        <section
          className="gui-slot is-mounted"
          data-slot="mod-gui-mount"
          aria-label="GUI Mod Mount Slot"
        >
          {hasCustomUi && activeMod?.ui_panel_html ? (
            <div className="mod-ui-mount">
              <div className="mod-panel-header">
                <div className="mod-panel-title-block">
                  <span className="gui-slot-label">Mod UI Panel</span>
                  <div className="card-title-row">
                    <h3 className="gui-slot-title">{customTitle}</h3>
                    <span className="pill is-muted">{activeMod.name}</span>
                  </div>
                </div>
                <button
                  type="button"
                  className="btn"
                  onClick={() => setShowBuiltinGit((prev) => !prev)}
                >
                  {showBuiltinGit
                    ? "Show Mod UI Panel"
                    : "Switch to Git Panel"}
                </button>
              </div>

              {showBuiltinGit ? (
                <GitModPanel
                  isTauri={isTauri}
                  activeModName={activeMod.name}
                />
              ) : (
                <iframe
                  title={customTitle}
                  srcDoc={activeMod.ui_panel_html}
                  sandbox="allow-scripts"
                  className="mod-iframe"
                />
              )}
            </div>
          ) : (
            <GitModPanel
              isTauri={isTauri}
              activeModName={activeMod?.name ?? null}
            />
          )}
        </section>
    </>
  );
}
