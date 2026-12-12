import { useState } from "react";
import type { ProfileUsageTotals, UsageDashboardDto } from "../types";
import { ProviderUsage } from "./ProviderUsage";

interface UsagePanelProps {
  usageSummary: UsageDashboardDto | null;
  isLoading: boolean;
  isTauri: boolean;
  onRefresh: () => void;
}

const DEFAULT_PROFILE_ORDER = ["company", "personal", "study"];

export function formatTokens(count: number): string {
  return count.toLocaleString("en-US");
}

export function formatCostUsd(cost?: number | null): string {
  if (!cost || cost <= 0) return "local";
  if (cost < 0.0001) return "<$0.0001";
  if (cost < 0.01) return `$${cost.toFixed(4)}`;
  if (cost < 1) return `$${cost.toFixed(3)}`;
  return `$${cost.toFixed(2)}`;
}

function buildProfileCards(
  byProfile: ProfileUsageTotals[]
): ProfileUsageTotals[] {
  const map = new Map<string, ProfileUsageTotals>();
  for (const item of byProfile) {
    map.set(item.profile, item);
  }

  const orderedNames = [...DEFAULT_PROFILE_ORDER];
  for (const item of byProfile) {
    if (!orderedNames.includes(item.profile)) {
      orderedNames.push(item.profile);
    }
  }

  return orderedNames.map(
    (name) =>
      map.get(name) ?? {
        profile: name,
        turns: 0,
        total_tokens: 0,
        cached_tokens: 0,
        total_cost_usd: 0,
        avg_latency_ms: 0,
      }
  );
}

export function UsagePanel({
  usageSummary,
  isLoading,
  isTauri,
  onRefresh,
}: UsagePanelProps) {
  const [view, setView] = useState<"providers" | "profiles">("providers");
  const [refreshKey, setRefreshKey] = useState(0);
  const profileCards = buildProfileCards(usageSummary?.by_profile ?? []);
  const dailyRows = usageSummary?.daily ?? [];
  const todayTokens = usageSummary?.today_tokens ?? 0;
  const todayCost = usageSummary?.today_cost_usd ?? 0;

  return (
    <section className="card usage-panel" aria-label="Usage and Cost Meter">
      <div className="card-header usage-panel-header">
        <div>
          <div className="card-title-row">
            <h2 className="card-title">Usage &amp; Cost Meter</h2>
            <span className="pill is-muted">SQLite</span>
            <span className="pill is-accent">
              Today · {formatTokens(todayTokens)} tok ·{" "}
              {formatCostUsd(todayCost)}
            </span>
          </div>
          <p className="card-desc">
            Turns, tokens, latency, and estimated API cost, split by provider or
            by profile.
          </p>
        </div>

        <button
          type="button"
          className="btn"
          onClick={() => {
            onRefresh();
            setRefreshKey((k) => k + 1);
          }}
          disabled={!isTauri || isLoading}
        >
          {isLoading ? "Refreshing…" : "Refresh"}
        </button>
      </div>

      <div className="pu-tabs" role="tablist" aria-label="Group usage by">
        <button
          type="button"
          role="tab"
          aria-selected={view === "providers"}
          className={view === "providers" ? "is-active" : ""}
          onClick={() => setView("providers")}
        >
          By provider
        </button>
        <button
          type="button"
          role="tab"
          aria-selected={view === "profiles"}
          className={view === "profiles" ? "is-active" : ""}
          onClick={() => setView("profiles")}
        >
          By profile
        </button>
      </div>

      {view === "providers" ? (
        <ProviderUsage
          isTauri={isTauri}
          profiles={profileCards.map((p) => p.profile)}
          refreshKey={refreshKey}
        />
      ) : (
      <>
      {/* Profile Comparison Cards */}
      <div className="usage-profile-grid" role="list">
        {profileCards.map((item) => (
          <article
            key={item.profile}
            className={`usage-profile-card ${
              item.turns === 0 ? "is-empty" : ""
            }`}
            role="listitem"
          >
            <div className="usage-profile-card-head">
              <span className="usage-profile-name">{item.profile}</span>
              <span className="usage-profile-cost">
                {formatCostUsd(item.total_cost_usd)}
              </span>
            </div>

            <div className="usage-profile-primary">
              <span className="usage-profile-tokens">
                {formatTokens(item.total_tokens)}
              </span>
              <span className="usage-profile-tokens-unit">tokens</span>
            </div>

            <div className="usage-profile-stats">
              <div className="usage-stat-pair">
                <span className="usage-stat-label">Turns</span>
                <span className="usage-stat-val">{item.turns}</span>
              </div>
              <div className="usage-stat-pair">
                <span className="usage-stat-label">Cached</span>
                <span className="usage-stat-val">
                  {formatTokens(item.cached_tokens)}
                </span>
              </div>
              <div className="usage-stat-pair">
                <span className="usage-stat-label">Avg Latency</span>
                <span className="usage-stat-val">
                  {item.turns > 0 ? `${item.avg_latency_ms}ms` : "—"}
                </span>
              </div>
            </div>
          </article>
        ))}
      </div>

      {/* Daily Usage Table */}
      <div className="usage-daily-section">
        <div className="section-header">
          <span className="section-title">Daily Usage (Last 14 Days)</span>
          <span className="pill is-muted">
            {dailyRows.length} {dailyRows.length === 1 ? "entry" : "entries"}
          </span>
        </div>

        {dailyRows.length === 0 ? (
          <div className="git-empty">
            {isTauri
              ? "No usage recorded yet. Send a message in Chat to populate per-profile metrics."
              : "Tauri runtime required to load local SQLite usage history."}
          </div>
        ) : (
          <div className="usage-table-wrap">
            <table className="usage-table">
              <thead>
                <tr>
                  <th>Date</th>
                  <th>Profile</th>
                  <th className="is-num">Turns</th>
                  <th className="is-num">Prompt</th>
                  <th className="is-num">Cached</th>
                  <th className="is-num">Output</th>
                  <th className="is-num">Avg Latency</th>
                  <th className="is-num">Est. Cost</th>
                </tr>
              </thead>
              <tbody>
                {dailyRows.map((row) => (
                  <tr key={`${row.date}-${row.profile}`}>
                    <td className="is-mono">{row.date}</td>
                    <td>
                      <span className="pill is-muted">{row.profile}</span>
                    </td>
                    <td className="is-num is-mono">{row.turns}</td>
                    <td className="is-num is-mono">
                      {formatTokens(row.prompt_tokens)}
                    </td>
                    <td className="is-num is-mono">
                      {formatTokens(row.cached_tokens)}
                    </td>
                    <td className="is-num is-mono">
                      {formatTokens(row.output_tokens)}
                    </td>
                    <td className="is-num is-mono">{row.avg_latency_ms}ms</td>
                    <td className="is-num is-mono usage-cost-cell">
                      {formatCostUsd(row.total_cost_usd)}
                    </td>
                  </tr>
                ))}
              </tbody>
            </table>
          </div>
        )}
      </div>
      </>
      )}
    </section>
  );
}
