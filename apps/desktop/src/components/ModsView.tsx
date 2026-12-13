import { useCallback, useEffect, useMemo, useRef, useState, type KeyboardEvent } from "react";
import { formatIpcError, listManagedMods } from "../ipc";
import type { ManagedModsDto, ModSummaryDto } from "../types";
import { GitModPanel } from "./GitModPanel";
import { ModBrowser } from "./ModBrowser";
import { useModInstaller } from "./ModInstallDialog";
import { ModManager } from "./ModManager";

type ModsTab = "installed" | "browse";

const TABS: ModsTab[] = ["installed", "browse"];

interface ModsViewProps {
  mods: ModSummaryDto[];
  /** incremented whenever mods change on disk or via hot-reload */
  modsRevision?: number;
  /** the mod active in Chat (by name) */
  selectedMod: string | null;
  isTauri: boolean;
  onSelectMod: (modName: string) => void;
  onUseInChat: (modName: string) => void;
  /** reload the app-wide mod list after install / enable / uninstall */
  onModsChanged: () => void;
}

export function ModsView({ mods, modsRevision, selectedMod, isTauri, onUseInChat, onModsChanged }: ModsViewProps) {
  const [tab, setTab] = useState<ModsTab>("installed");
  const [managed, setManaged] = useState<ManagedModsDto | null>(null);
  const [managedError, setManagedError] = useState<string | null>(null);
  const [installedVersion, setInstalledVersion] = useState(0);
  const tabRefs = useRef<Record<ModsTab, HTMLButtonElement | null>>({ installed: null, browse: null });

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

  const prevModsRevisionRef = useRef(modsRevision);
  useEffect(() => {
    if (modsRevision === undefined || modsRevision === prevModsRevisionRef.current) {
      return;
    }
    prevModsRevisionRef.current = modsRevision;
    void reloadManaged();
    setInstalledVersion((v) => v + 1);
  }, [modsRevision, reloadManaged]);

  const handleChanged = useCallback(() => {
    void reloadManaged();
    setInstalledVersion((v) => v + 1);
    onModsChanged();
  }, [reloadManaged, onModsChanged]);

  const profileOptions = useMemo(() => managed?.profiles ?? [], [managed]);
  const installer = useModInstaller(profileOptions, handleChanged);

  const total = managed?.mods.length ?? mods.length;
  const off = managed?.mods.filter((m) => !m.enabled).length ?? 0;
  const tabLabel: Record<ModsTab, string> = {
    installed: total ? `Installed · ${total}${off ? ` (${off} off)` : ""}` : "Installed",
    browse: "Browse",
  };

  // tablist keyboard pattern: arrows move between tabs, Home/End jump
  const onTabKeyDown = (e: KeyboardEvent<HTMLButtonElement>) => {
    const i = TABS.indexOf(tab);
    let next: ModsTab | null = null;
    if (e.key === "ArrowRight") next = TABS[(i + 1) % TABS.length];
    else if (e.key === "ArrowLeft") next = TABS[(i - 1 + TABS.length) % TABS.length];
    else if (e.key === "Home") next = TABS[0];
    else if (e.key === "End") next = TABS[TABS.length - 1];
    if (!next) return;
    e.preventDefault();
    setTab(next);
    tabRefs.current[next]?.focus();
  };

  return (
    <div className="mods-view">
      <div className="mods-container">
        <div className="mods-tabs profile-switcher" role="tablist" aria-label="Mods">
          {TABS.map((id) => (
            <button
              key={id}
              ref={(el) => {
                tabRefs.current[id] = el;
              }}
              type="button"
              role="tab"
              id={`mods-tab-${id}`}
              aria-selected={tab === id}
              aria-controls={`mods-panel-${id}`}
              tabIndex={tab === id ? 0 : -1}
              className={`profile-pill ${tab === id ? "is-active" : ""}`}
              onClick={() => setTab(id)}
              onKeyDown={onTabKeyDown}
            >
              {tabLabel[id]}
            </button>
          ))}
        </div>

        <div
          role="tabpanel"
          id={`mods-panel-${tab}`}
          aria-labelledby={`mods-tab-${tab}`}
          className="mods-panel"
        >
          {tab === "installed" &&
            (isTauri ? (
              <>
                <ModManager
                  data={managed}
                  loadError={managedError}
                  busySource={installer.busySource}
                  summaries={mods}
                  activeInChat={selectedMod}
                  onUseInChat={onUseInChat}
                  onChanged={handleChanged}
                  onUpdate={(src, ref) => void installer.start(src, ref)}
                />
                <details className="mods-builtin-git">
                  <summary>Built-in panel: Git status of the workspace</summary>
                  <p className="card-desc">
                    Not part of any mod. Shows the changed files and diff of the current workspace.
                  </p>
                  <GitModPanel isTauri={isTauri} activeModName={null} />
                </details>
              </>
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
      </div>
      {installer.dialog}
    </div>
  );
}
