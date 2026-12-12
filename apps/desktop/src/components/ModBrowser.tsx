import { useCallback, useEffect, useRef, useState } from "react";
import {
  formatIpcError,
  modMarketRepoMods,
  modMarketSearch,
  openExternalUrl,
} from "../ipc";
import type { MarketSort, RemoteMod, RepoCard } from "../types";
import { Icon } from "./Icon";

/** Repos whose manifests load automatically; the rest load on demand (saves GitHub rate limit). */
const AUTO_LOAD_REPOS = 8;

type RepoMods =
  | { kind: "idle" }
  | { kind: "loading" }
  | { kind: "loaded"; mods: RemoteMod[] }
  | { kind: "error"; message: string };

interface ModBrowserProps {
  isTauri: boolean;
  /** source of an install currently being fetched, to show a spinner on that row */
  busySource: string | null;
  onInstall: (source: string, gitRef?: string) => void;
  /** bump to re-check installed badges after an install/uninstall */
  installedVersion: number;
}

export function ModBrowser({ isTauri, busySource, onInstall, installedVersion }: ModBrowserProps) {
  const [query, setQuery] = useState("");
  const [sort, setSort] = useState<MarketSort>("stars");
  const [cards, setCards] = useState<RepoCard[] | null>(null);
  const [repoMods, setRepoMods] = useState<Record<string, RepoMods>>({});
  const [isSearching, setIsSearching] = useState(false);
  const [searchError, setSearchError] = useState<string | null>(null);
  const [directSource, setDirectSource] = useState("");
  const searchSeq = useRef(0);

  const loadRepo = useCallback(async (card: RepoCard, refresh = false) => {
    const key = `${card.owner}/${card.repo}`;
    setRepoMods((prev) => ({ ...prev, [key]: { kind: "loading" } }));
    try {
      const mods = await modMarketRepoMods(card, refresh);
      setRepoMods((prev) => ({ ...prev, [key]: { kind: "loaded", mods } }));
    } catch (err) {
      setRepoMods((prev) => ({
        ...prev,
        [key]: { kind: "error", message: formatIpcError(err) },
      }));
    }
  }, []);

  const runSearch = useCallback(
    async (refresh = false) => {
      if (!isTauri) return;
      const seq = ++searchSeq.current;
      setIsSearching(true);
      setSearchError(null);
      try {
        const found = await modMarketSearch(query, sort, refresh);
        if (seq !== searchSeq.current) return;
        setCards(found);
        setRepoMods({});
        found.slice(0, AUTO_LOAD_REPOS).forEach((c) => void loadRepo(c, refresh));
      } catch (err) {
        if (seq === searchSeq.current) setSearchError(formatIpcError(err));
      } finally {
        if (seq === searchSeq.current) setIsSearching(false);
      }
    },
    [isTauri, query, sort, loadRepo]
  );

  // initial load + re-sort; typing waits for Enter / Search
  useEffect(() => {
    void runSearch();
  }, [sort, isTauri]);

  // refresh "installed" badges (served from cache, no extra GitHub calls)
  useEffect(() => {
    if (installedVersion === 0 || !cards) return;
    cards.forEach((c) => {
      const state = repoMods[`${c.owner}/${c.repo}`];
      if (state?.kind === "loaded") void loadRepo(c);
    });
  }, [installedVersion]);

  if (!isTauri) {
    return (
      <div className="mods-empty">
        Browsing mods needs the omegaZ desktop app (it calls GitHub and git on your machine).
      </div>
    );
  }

  return (
    <div className="market">
      <div className="market-toolbar">
        <form
          className="market-search"
          onSubmit={(e) => {
            e.preventDefault();
            void runSearch();
          }}
        >
          <input
            className="workbench-input"
            type="search"
            placeholder="Search mods on GitHub (topic: omegaz-mod)"
            value={query}
            onChange={(e) => setQuery(e.target.value)}
            aria-label="Search mods"
          />
          <select
            className="market-sort"
            value={sort}
            onChange={(e) => setSort(e.target.value as MarketSort)}
            aria-label="Sort"
          >
            <option value="stars">Most stars</option>
            <option value="updated">Recently updated</option>
            <option value="relevance">Best match</option>
          </select>
          <button type="submit" className="btn" disabled={isSearching}>
            {isSearching ? "Searching…" : "Search"}
          </button>
          <button
            type="button"
            className="icon-btn"
            onClick={() => void runSearch(true)}
            disabled={isSearching}
            title="Skip the 30-minute cache and fetch from GitHub"
          >
            Refresh
          </button>
        </form>

        <form
          className="market-direct"
          onSubmit={(e) => {
            e.preventDefault();
            const src = directSource.trim();
            if (src) onInstall(src);
          }}
        >
          <input
            className="workbench-input"
            placeholder="Install from git: owner/repo[/subdir][@ref]"
            value={directSource}
            onChange={(e) => setDirectSource(e.target.value)}
            aria-label="Install from git source"
          />
          <button
            type="submit"
            className="btn"
            disabled={!directSource.trim() || busySource !== null}
          >
            {busySource !== null && busySource === directSource.trim() ? "Fetching…" : "Install"}
          </button>
        </form>
      </div>

      <p className="market-disclaimer">
        Listings come from public GitHub repos tagged <code>omegaz-mod</code>. Nobody reviews
        them. Read a mod's code before installing it.
      </p>

      {searchError && (
        <div className="install-alert is-error" role="alert">
          {searchError}
        </div>
      )}

      {cards && cards.length === 0 && !isSearching && !searchError && (
        <div className="mods-empty">
          No mods found{query ? ` for "${query}"` : ""}. Publish one by adding the{" "}
          <code>omegaz-mod</code> topic to a public repo with an <code>omegaz-mod.toml</code>.
        </div>
      )}

      {cards?.map((card) => {
        const key = `${card.owner}/${card.repo}`;
        const state = repoMods[key] ?? { kind: "idle" };
        return (
          <article key={key} className="market-card">
            <header className="market-card-head">
              <div className="market-card-title">
                <button
                  type="button"
                  className="link-btn market-repo"
                  onClick={() => void openExternalUrl(card.html_url)}
                  title="Open on GitHub"
                >
                  {key}
                </button>
                {card.description && <p className="card-desc">{card.description}</p>}
              </div>
              <div className="market-card-meta">
                <span title="Stars">
                  <Icon name="star" size={11} /> {card.stars}
                </span>
                {card.language && <span>{card.language}</span>}
                {card.pushed_at && <span>pushed {relativeDate(card.pushed_at)}</span>}
              </div>
            </header>

            {state.kind === "idle" && (
              <button type="button" className="icon-btn" onClick={() => void loadRepo(card)}>
                Show mods
              </button>
            )}
            {state.kind === "loading" && <div className="market-row-muted">Reading manifests…</div>}
            {state.kind === "error" && (
              <div className="market-row-muted is-error">
                {state.message}{" "}
                <button type="button" className="link-btn" onClick={() => void loadRepo(card, true)}>
                  Retry
                </button>
              </div>
            )}
            {state.kind === "loaded" &&
              (state.mods.length === 0 ? (
                <div className="market-row-muted">No valid omegaz-mod.toml in this repo.</div>
              ) : (
                <ul className="market-mods">
                  {state.mods.map((m) => (
                    <li key={m.source} className="market-mod">
                      <div className="market-mod-main">
                        <div className="card-title-row">
                          <span className="market-mod-name">{m.name}</span>
                          <span className="pill">v{m.version}</span>
                          {levels(m).map((l) => (
                            <span key={l} className="pill is-muted" title={LEVEL_TITLES[l]}>
                              {l}
                            </span>
                          ))}
                          {m.has_build && (
                            <span className="pill is-muted" title="Runs build commands on install">
                              build
                            </span>
                          )}
                        </div>
                        {m.description && <p className="market-mod-desc">{m.description}</p>}
                        {m.path && <code className="market-mod-path">{m.path}</code>}
                      </div>
                      {m.installed ? (
                        <span className="pill is-accent">Installed</span>
                      ) : (
                        <button
                          type="button"
                          className="btn btn-primary"
                          disabled={busySource !== null}
                          onClick={() => onInstall(m.source)}
                        >
                          {busySource === m.source ? "Fetching…" : "Install"}
                        </button>
                      )}
                    </li>
                  ))}
                </ul>
              ))}
          </article>
        );
      })}
    </div>
  );
}

const LEVEL_TITLES: Record<string, string> = {
  L1: "Prompt and knowledge",
  L2: "Tools the model can call",
  L3: "UI panel",
};

function levels(m: RemoteMod): string[] {
  const out = ["L1"];
  if (m.tools > 0) out.push("L2");
  if (m.has_ui) out.push("L3");
  return out;
}

function relativeDate(iso: string): string {
  const then = Date.parse(iso);
  if (Number.isNaN(then)) return iso.slice(0, 10);
  const days = Math.floor((Date.now() - then) / 86_400_000);
  if (days <= 0) return "today";
  if (days === 1) return "yesterday";
  if (days < 30) return `${days}d ago`;
  if (days < 365) return `${Math.floor(days / 30)}mo ago`;
  return `${Math.floor(days / 365)}y ago`;
}
