import { useCallback, useEffect, useMemo, useState } from "react";
import { formatIpcError, getProviderQuotas, getProviderUsage } from "../ipc";
import type {
  DailyProviderUsage,
  ProviderQuota,
  ProviderUsageDto,
  ProviderUsageTotals,
  QuotaBucket,
} from "../types";
import { Icon } from "./Icon";
import { ProviderIcon } from "./ProviderPicker";

const RANGES: Array<{ days: number; label: string }> = [
  { days: 1, label: "Today" },
  { days: 7, label: "7 days" },
  { days: 30, label: "30 days" },
  { days: 0, label: "All time" },
];

/** Providers billed by subscription or running locally: no per-token cost to show */
const FLAT_RATE = new Set(["ollama", "agy-cli", "claude-code", "opencode", "gemini-cli"]);

const PROVIDER_META: Record<string, { label: string; color: string; billing: string }> = {
  "claude-code": { label: "Claude Code", color: "#d97757", billing: "Subscription" },
  anthropic: { label: "Anthropic API", color: "#d4a72c", billing: "Pay per token" },
  "agy-cli": { label: "Antigravity", color: "#4f7cff", billing: "Subscription" },
  "gemini-cli": { label: "Gemini CLI", color: "#22a3c9", billing: "Subscription" },
  gemini: { label: "Gemini API", color: "#0e8fb0", billing: "Pay per token" },
  openai: { label: "OpenAI API", color: "#10a37f", billing: "Pay per token" },
  opencode: { label: "OpenCode", color: "#9b6cff", billing: "Subscription" },
  ollama: { label: "Ollama", color: "#8a8f98", billing: "Local" },
};

export function providerMeta(id: string) {
  return PROVIDER_META[id] ?? { label: id, color: "#a1a1aa", billing: "—" };
}

function formatTokens(n: number): string {
  if (n >= 1_000_000) return `${(n / 1_000_000).toFixed(n >= 10_000_000 ? 0 : 1)}M`;
  if (n >= 10_000) return `${Math.round(n / 1000)}k`;
  if (n >= 1000) return `${(n / 1000).toFixed(1)}k`;
  return n.toLocaleString("en-US");
}

function formatCost(provider: string, cost: number): string {
  if (FLAT_RATE.has(provider) || cost <= 0) return providerMeta(provider).billing;
  if (cost < 0.01) return "<$0.01";
  return `$${cost.toFixed(2)}`;
}

function formatAgo(unixSecs: number): string {
  if (!unixSecs) return "never";
  const diff = Date.now() / 1000 - unixSecs;
  if (diff < 60) return "just now";
  if (diff < 3600) return `${Math.floor(diff / 60)}m ago`;
  if (diff < 86_400) return `${Math.floor(diff / 3600)}h ago`;
  return `${Math.floor(diff / 86_400)}d ago`;
}

function formatLatency(ms: number): string {
  return ms >= 1000 ? `${(ms / 1000).toFixed(1)}s` : `${ms}ms`;
}

/**
 * Usage split by provider: share of turns, tokens, cost (for pay-per-token APIs),
 * latency, per-model breakdown, and a daily stacked chart.
 */
export function ProviderUsage({
  isTauri,
  profiles,
  refreshKey,
}: {
  isTauri: boolean;
  profiles: string[];
  /** bump to reload (e.g. after the parent's Refresh) */
  refreshKey?: number;
}) {
  const [days, setDays] = useState(7);
  const [profile, setProfile] = useState<string | null>(null);
  const [data, setData] = useState<ProviderUsageDto | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [loading, setLoading] = useState(false);
  const [expanded, setExpanded] = useState<string | null>(null);

  const load = useCallback(async () => {
    if (!isTauri) return;
    setLoading(true);
    try {
      setData(await getProviderUsage(days, profile));
      setError(null);
    } catch (err) {
      setError(formatIpcError(err));
    } finally {
      setLoading(false);
    }
  }, [isTauri, days, profile]);

  useEffect(() => {
    void load();
  }, [load, refreshKey]);

  const providers = data?.providers ?? [];

  // plan limits: the CLI agents (they have subscriptions) plus anything used in this range
  const [quotas, setQuotas] = useState<ProviderQuota[] | null>(null);
  const quotaIds = useMemo(
    () =>
      [...new Set([...QUOTA_PROVIDERS, ...providers.map((p) => p.provider)])].sort(),
    [providers]
  );
  useEffect(() => {
    if (!isTauri) return;
    let cancelled = false;
    getProviderQuotas(quotaIds)
      .then((q) => {
        if (!cancelled) setQuotas(q);
      })
      .catch(() => {
        if (!cancelled) setQuotas([]);
      });
    return () => {
      cancelled = true;
    };
  }, [isTauri, quotaIds.join(","), refreshKey]); // eslint-disable-line react-hooks/exhaustive-deps
  const totalTurns = providers.reduce((n, p) => n + p.turns, 0);
  const totalTokens = providers.reduce((n, p) => n + p.prompt_tokens + p.output_tokens, 0);
  const totalCost = providers.reduce((n, p) => n + p.total_cost_usd, 0);

  return (
    <div className="pu">
      <div className="pu-toolbar">
        <div className="pu-segment" role="group" aria-label="Time range">
          {RANGES.map((r) => (
            <button
              key={r.days}
              type="button"
              className={days === r.days ? "is-active" : ""}
              aria-pressed={days === r.days}
              onClick={() => setDays(r.days)}
            >
              {r.label}
            </button>
          ))}
        </div>
        <select
          className="pu-select"
          value={profile ?? ""}
          onChange={(e) => setProfile(e.target.value || null)}
          aria-label="Filter by profile"
        >
          <option value="">All profiles</option>
          {profiles.map((p) => (
            <option key={p} value={p}>
              {p}
            </option>
          ))}
        </select>
        {loading && <span className="pu-muted">Loading…</span>}
      </div>

      {error && (
        <div className="pu-error" role="alert">
          {error}
        </div>
      )}

      {!isTauri ? (
        <div className="git-empty">Tauri runtime required to load usage history.</div>
      ) : providers.length === 0 && !loading ? (
        <div className="git-empty">
          No turns in this range. Usage is recorded per provider each time you chat.
        </div>
      ) : (
        <>
          <div className="pu-summary">
            <div>
              <span className="pu-summary-val">{totalTurns.toLocaleString("en-US")}</span>
              <span className="pu-summary-label">turns</span>
            </div>
            <div>
              <span className="pu-summary-val">{formatTokens(totalTokens)}</span>
              <span className="pu-summary-label">tokens</span>
            </div>
            <div>
              <span className="pu-summary-val">
                {totalCost > 0 ? `$${totalCost.toFixed(2)}` : "$0"}
              </span>
              <span className="pu-summary-label">API spend (est.)</span>
            </div>
            <div>
              <span className="pu-summary-val">{providers.length}</span>
              <span className="pu-summary-label">
                {providers.length === 1 ? "provider" : "providers"}
              </span>
            </div>
          </div>

          <PlanLimits quotas={quotas} />

          <ShareBar providers={providers} totalTurns={totalTurns} />

          <ul className="pu-list">
            {providers.map((p) => (
              <ProviderRow
                key={p.provider}
                p={p}
                share={totalTurns ? p.turns / totalTurns : 0}
                open={expanded === p.provider}
                onToggle={() => setExpanded((cur) => (cur === p.provider ? null : p.provider))}
              />
            ))}
          </ul>

          <DailyChart daily={data?.daily ?? []} days={days === 0 ? 30 : days} />
        </>
      )}
    </div>
  );
}

/** CLI agents bought as a subscription: worth checking their remaining plan */
const QUOTA_PROVIDERS = ["agy-cli", "claude-code", "gemini-cli", "opencode"];

function formatResetIn(unixSecs: number | null): string | null {
  if (!unixSecs) return null;
  const diff = unixSecs - Date.now() / 1000;
  if (diff <= 0) return "resets now";
  const d = Math.floor(diff / 86_400);
  const h = Math.floor((diff % 86_400) / 3600);
  const m = Math.floor((diff % 3600) / 60);
  if (d > 0) return `resets in ${d}d ${h}h`;
  if (h > 0) return `resets in ${h}h ${m}m`;
  return `resets in ${m}m`;
}

function windowLabel(b: QuotaBucket): string {
  const w = b.window === "5h" ? "5-hour" : b.window === "weekly" ? "Weekly" : b.window;
  return b.group ? `${b.group} · ${w}` : w;
}

/** Remaining 5-hour / weekly plan for each subscription agent. */
function PlanLimits({ quotas }: { quotas: ProviderQuota[] | null }) {
  if (quotas === null) {
    return <div className="pu-limits-loading">Checking plan limits…</div>;
  }
  const withData = quotas.filter((q) => q.status === "ok" && q.buckets.length > 0);
  const missing = quotas.filter((q) => q.status === "unavailable");
  if (withData.length === 0 && missing.length === 0) return null;
  return (
    <section className="pu-limits" aria-label="Plan limits">
      <div className="section-header">
        <span className="section-title">Plan remaining</span>
      </div>
      <div className="pu-limits-grid">
        {withData.map((q) => (
          <article key={q.provider} className="pu-limit-card">
            <header>
              <ProviderIcon providerId={q.provider} size={14} />
              <span className="pu-limit-name">{providerMeta(q.provider).label}</span>
              {q.as_of && <span className="pu-muted">{formatAgo(q.as_of)}</span>}
            </header>
            {q.buckets.map((b, i) => {
              const pct = Math.round(b.remaining_fraction * 100);
              const level = pct <= 15 ? "is-low" : pct <= 40 ? "is-mid" : "is-ok";
              return (
                <div key={i} className="pu-bucket">
                  <div className="pu-bucket-top">
                    <span>{windowLabel(b)}</span>
                    <span className={`pu-bucket-pct ${level}`}>{pct}% left</span>
                  </div>
                  <div
                    className={`pu-bucket-bar ${level}`}
                    role="meter"
                    aria-valuemin={0}
                    aria-valuemax={100}
                    aria-valuenow={pct}
                    aria-label={`${windowLabel(b)}: ${pct}% left`}
                  >
                    <span style={{ width: `${pct}%` }} />
                  </div>
                  {formatResetIn(b.resets_at) && (
                    <span className="pu-bucket-reset">{formatResetIn(b.resets_at)}</span>
                  )}
                </div>
              );
            })}
            {q.note && <p className="pu-limit-note">{q.note}</p>}
          </article>
        ))}
      </div>
      {missing.length > 0 && (
        <ul className="pu-limit-missing">
          {missing.map((q) => (
            <li key={q.provider}>
              <ProviderIcon providerId={q.provider} size={12} />
              <strong>{providerMeta(q.provider).label}</strong>
              <span>{q.note}</span>
            </li>
          ))}
        </ul>
      )}
    </section>
  );
}

function ShareBar({
  providers,
  totalTurns,
}: {
  providers: ProviderUsageTotals[];
  totalTurns: number;
}) {
  if (!totalTurns) return null;
  return (
    <div className="pu-share" role="img" aria-label="Share of turns by provider">
      {providers.map((p) => (
        <span
          key={p.provider}
          style={{ flexGrow: p.turns, background: providerMeta(p.provider).color }}
          title={`${providerMeta(p.provider).label}: ${Math.round((p.turns / totalTurns) * 100)}% of turns`}
        />
      ))}
    </div>
  );
}

function ProviderRow({
  p,
  share,
  open,
  onToggle,
}: {
  p: ProviderUsageTotals;
  share: number;
  open: boolean;
  onToggle: () => void;
}) {
  const meta = providerMeta(p.provider);
  const tokens = p.prompt_tokens + p.output_tokens;
  const noTokenData = p.turns_without_tokens === p.turns;
  return (
    <li className={`pu-row ${open ? "is-open" : ""}`}>
      <button type="button" className="pu-row-main" onClick={onToggle} aria-expanded={open}>
        <span className="pu-row-name">
          <span className="pu-swatch" style={{ background: meta.color }} />
          <ProviderIcon providerId={p.provider} size={14} />
          <span>{meta.label}</span>
          <span className="pu-muted">{Math.round(share * 100)}%</span>
        </span>
        <span className="pu-cell">
          <span className="pu-cell-val">{p.turns.toLocaleString("en-US")}</span>
          <span className="pu-cell-label">turns</span>
        </span>
        <span className="pu-cell" title={noTokenData ? "This provider doesn't report token counts" : undefined}>
          <span className="pu-cell-val">{noTokenData ? "—" : formatTokens(tokens)}</span>
          <span className="pu-cell-label">
            {noTokenData ? "not reported" : `${formatTokens(p.prompt_tokens)} in · ${formatTokens(p.output_tokens)} out`}
          </span>
        </span>
        <span className="pu-cell">
          <span className="pu-cell-val">{formatLatency(p.avg_latency_ms)}</span>
          <span className="pu-cell-label">avg response</span>
        </span>
        <span className="pu-cell">
          <span className="pu-cell-val">{formatCost(p.provider, p.total_cost_usd)}</span>
          <span className="pu-cell-label">{formatAgo(p.last_used_at)}</span>
        </span>
        <span className="pu-chevron"><Icon name="chevron-down" size={13} /></span>
      </button>

      {open && (
        <table className="pu-models">
          <thead>
            <tr>
              <th>Model</th>
              <th className="is-num">Turns</th>
              <th className="is-num">Input</th>
              <th className="is-num">Output</th>
              <th className="is-num">Avg</th>
              <th className="is-num">Cost</th>
            </tr>
          </thead>
          <tbody>
            {p.models.map((m) => (
              <tr key={m.model}>
                <td className="is-mono">{m.model}</td>
                <td className="is-num">{m.turns}</td>
                <td className="is-num">{formatTokens(m.prompt_tokens)}</td>
                <td className="is-num">{formatTokens(m.output_tokens)}</td>
                <td className="is-num">{formatLatency(m.avg_latency_ms)}</td>
                <td className="is-num">{formatCost(p.provider, m.total_cost_usd)}</td>
              </tr>
            ))}
          </tbody>
        </table>
      )}
    </li>
  );
}

/** Stacked bars of turns per day, colored by provider */
function DailyChart({ daily, days }: { daily: DailyProviderUsage[]; days: number }) {
  const { columns, max, providers } = useMemo(() => {
    const byDate = new Map<string, DailyProviderUsage[]>();
    for (const d of daily) {
      const list = byDate.get(d.date) ?? [];
      list.push(d);
      byDate.set(d.date, list);
    }
    const cols: Array<{ date: string; items: DailyProviderUsage[]; total: number }> = [];
    const today = new Date();
    for (let i = days - 1; i >= 0; i--) {
      const dt = new Date(Date.UTC(today.getUTCFullYear(), today.getUTCMonth(), today.getUTCDate() - i));
      const key = dt.toISOString().slice(0, 10);
      const items = byDate.get(key) ?? [];
      cols.push({ date: key, items, total: items.reduce((n, x) => n + x.turns, 0) });
    }
    const seen = [...new Set(daily.map((d) => d.provider))];
    return { columns: cols, max: Math.max(1, ...cols.map((c) => c.total)), providers: seen };
  }, [daily, days]);

  if (days <= 1 || daily.length === 0) return null;

  return (
    <div className="pu-chart-wrap">
      <div className="section-header">
        <span className="section-title">Turns per day</span>
        <span className="pu-legend">
          {providers.map((p) => (
            <span key={p}>
              <span className="pu-swatch" style={{ background: providerMeta(p).color }} />
              {providerMeta(p).label}
            </span>
          ))}
        </span>
      </div>
      <div className="pu-chart" role="img" aria-label="Turns per day by provider">
        {columns.map((c) => (
          <div
            key={c.date}
            className="pu-col"
            title={`${c.date}\n${c.items.map((x) => `${providerMeta(x.provider).label}: ${x.turns}`).join("\n") || "no turns"}`}
          >
            <div className="pu-stack" style={{ height: `${(c.total / max) * 100}%` }}>
              {c.items.map((x) => (
                <span
                  key={x.provider}
                  style={{ flexGrow: x.turns, background: providerMeta(x.provider).color }}
                />
              ))}
            </div>
          </div>
        ))}
      </div>
      <div className="pu-chart-axis">
        <span>{columns[0]?.date.slice(5)}</span>
        <span>{columns[columns.length - 1]?.date.slice(5)}</span>
      </div>
    </div>
  );
}
