import { useEffect, useMemo, useState, type KeyboardEvent } from "react";
import { compareProviders, formatIpcError } from "../ipc";
import { MOD_KEY } from "../platform";
import type {
  ApiProviderStatusDto,
  CompareResultDto,
  DetectedCliProvider,
  ProfileSummaryDto,
} from "../types";
import { MarkdownRenderer } from "./MarkdownRenderer";
import { API_PROVIDERS, ProviderIcon } from "./ProviderPicker";
import { formatCostUsd, formatTokens } from "./UsagePanel";
import { Icon } from "./Icon";

interface CompareViewProps {
  activeProfile: ProfileSummaryDto | null;
  providers: DetectedCliProvider[];
  apiProviders: ApiProviderStatusDto[];
  selectedMod: string | null;
  isTauri: boolean;
  onContinueInChat: (
    providerId: string,
    prompt: string,
    reply: string,
    result: CompareResultDto
  ) => void;
}

interface SelectableProvider {
  id: string;
  label: string;
  kind: "cli" | "api";
  disabled: boolean;
  reason?: string;
  badge?: "strict" | "soon" | "missing" | "ready";
  badgeText?: string;
}

const MIN_COMPARE_PROVIDERS = 2;
const MAX_COMPARE_PROVIDERS = 4;

export function CompareView({
  activeProfile,
  providers,
  apiProviders,
  selectedMod,
  isTauri,
  onContinueInChat,
}: CompareViewProps) {
  const [selectedIds, setSelectedIds] = useState<string[]>([]);
  const [prompt, setPrompt] = useState("");
  const [lastPrompt, setLastPrompt] = useState("");
  const [results, setResults] = useState<CompareResultDto[]>([]);
  const [isComparing, setIsComparing] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [copiedProvider, setCopiedProvider] = useState<string | null>(null);

  const isStrict = activeProfile?.privacy === "strict";
  const allowedProviders = activeProfile?.allowed_providers ?? [];

  const selectableProviders = useMemo<SelectableProvider[]>(() => {
    const isBlockedByStrict = (id: string) =>
      isStrict && !allowedProviders.includes(id);

    const cliItems: SelectableProvider[] = providers.map((p) => {
      const blocked = isBlockedByStrict(p.id);
      const unwired = !p.wired_in_omegaz;
      const disabled = !p.installed || unwired || blocked;
      const reason = blocked
        ? "Blocked by strict privacy policy"
        : unwired
        ? "Coming soon"
        : !p.installed
        ? `${p.binary} not installed`
        : `${p.display_name} (${p.id})`;

      return {
        id: p.id,
        label: p.display_name,
        kind: "cli",
        disabled,
        reason,
        badge: blocked ? "strict" : unwired ? "soon" : undefined,
        badgeText: blocked ? "strict" : unwired ? "soon" : undefined,
      };
    });

    const apiStatusById = new Map(apiProviders.map((a) => [a.id, a]));
    const apiList =
      apiProviders.length > 0
        ? apiProviders.map((a) => ({ id: a.id, label: a.label }))
        : API_PROVIDERS;

    const apiItems: SelectableProvider[] = apiList.map((p) => {
      const blocked = isBlockedByStrict(p.id);
      const status = apiStatusById.get(p.id);
      const reason = blocked
        ? "Blocked by strict privacy policy"
        : status
        ? status.configured
          ? `${p.label} (${status.api_key_env} set)`
          : `${p.label} — set ${status.api_key_env} in environment`
        : `${p.label} (${p.id})`;

      return {
        id: p.id,
        label: p.label,
        kind: "api",
        disabled: blocked,
        reason,
        badge: blocked
          ? "strict"
          : status
          ? status.configured
            ? "ready"
            : "missing"
          : undefined,
        badgeText: blocked
          ? "strict"
          : status
          ? status.configured
            ? "key set"
            : "no key"
          : undefined,
      };
    });

    return [...cliItems, ...apiItems];
  }, [allowedProviders, apiProviders, isStrict, providers]);

  const enabledIds = useMemo(
    () => selectableProviders.filter((p) => !p.disabled).map((p) => p.id),
    [selectableProviders]
  );

  // Keep selections valid when profile / privacy allowlist changes, and auto-pick 2 defaults
  useEffect(() => {
    setSelectedIds((prev) => {
      const valid = prev.filter((id) => enabledIds.includes(id));
      if (valid.length >= MIN_COMPARE_PROVIDERS) {
        return valid.slice(0, MAX_COMPARE_PROVIDERS);
      }
      const next = [...valid];
      for (const id of enabledIds) {
        if (next.length >= MIN_COMPARE_PROVIDERS) break;
        if (!next.includes(id)) {
          next.push(id);
        }
      }
      return next;
    });
  }, [enabledIds]);

  useEffect(() => {
    if (!copiedProvider) return;
    const timer = window.setTimeout(() => setCopiedProvider(null), 1800);
    return () => window.clearTimeout(timer);
  }, [copiedProvider]);

  const toggleProvider = (id: string) => {
    setSelectedIds((prev) => {
      if (prev.includes(id)) {
        return prev.filter((item) => item !== id);
      }
      if (prev.length >= MAX_COMPARE_PROVIDERS) {
        return prev;
      }
      return [...prev, id];
    });
  };

  const canCompare =
    isTauri &&
    !isComparing &&
    prompt.trim().length > 0 &&
    selectedIds.length >= MIN_COMPARE_PROVIDERS &&
    selectedIds.length <= MAX_COMPARE_PROVIDERS;

  const handleRunCompare = async () => {
    const trimmed = prompt.trim();
    if (!canCompare || !trimmed) return;

    setIsComparing(true);
    setError(null);
    setLastPrompt(trimmed);

    try {
      const res = await compareProviders({
        profile: activeProfile?.name ?? "",
        prompt: trimmed,
        mod_name: selectedMod,
        providers: selectedIds,
      });
      setResults(res);
    } catch (err) {
      setError(formatIpcError(err));
    } finally {
      setIsComparing(false);
    }
  };

  const handlePromptKeyDown = (e: KeyboardEvent<HTMLTextAreaElement>) => {
    if ((e.metaKey || e.ctrlKey) && e.key === "Enter") {
      e.preventDefault();
      void handleRunCompare();
    }
  };

  const handleCopy = async (providerId: string, content: string) => {
    try {
      await navigator.clipboard.writeText(content);
      setCopiedProvider(providerId);
    } catch {
      const el = document.createElement("textarea");
      el.value = content;
      el.style.position = "fixed";
      el.style.opacity = "0";
      document.body.appendChild(el);
      el.select();
      document.execCommand("copy");
      document.body.removeChild(el);
      setCopiedProvider(providerId);
    }
  };

  const labelById = useMemo(
    () => new Map(selectableProviders.map((p) => [p.id, p.label])),
    [selectableProviders]
  );

  const gridCols = Math.min(
    MAX_COMPARE_PROVIDERS,
    Math.max(
      MIN_COMPARE_PROVIDERS,
      isComparing ? selectedIds.length : results.length || selectedIds.length
    )
  );

  return (
    <div className="compare-view">
      <div className="compare-container">
        <header className="compare-header">
          <div className="compare-header-text">
            <h1 className="compare-title">Compare Models</h1>
            <p className="compare-subtitle">
              Run one prompt across 2–4 providers in parallel and compare
              answers, latency, and cost side-by-side.
            </p>
          </div>
          <div className="compare-header-meta">
            {activeProfile && (
              <span
                className={`pill ${isStrict ? "is-accent" : "is-muted"}`}
                title={`Active profile: ${activeProfile.name} (${activeProfile.privacy})`}
              >
                {activeProfile.name} · {activeProfile.privacy}
              </span>
            )}
            {selectedMod && (
              <span className="pill is-accent" title={`Active mod: ${selectedMod}`}>
                mod: {selectedMod}
              </span>
            )}
          </div>
        </header>

        <section className="compare-provider-section" aria-label="Select providers">
          <div className="compare-provider-section-header">
            <span className="compare-section-label">
              Providers ({selectedIds.length}/{MAX_COMPARE_PROVIDERS} selected)
            </span>
            <span className="compare-section-hint">
              {selectedIds.length < MIN_COMPARE_PROVIDERS
                ? `Select at least ${MIN_COMPARE_PROVIDERS} providers`
                : selectedIds.length >= MAX_COMPARE_PROVIDERS
                ? "Maximum 4 providers selected"
                : "Click to toggle providers"}
            </span>
          </div>
          <div className="compare-provider-bar" role="group" aria-label="Providers to compare">
            {selectableProviders.map((p) => {
              const isSelected = selectedIds.includes(p.id);
              const atLimit =
                !isSelected && selectedIds.length >= MAX_COMPARE_PROVIDERS;
              const isDisabled = p.disabled || atLimit || isComparing;

              return (
                <button
                  key={p.id}
                  type="button"
                  aria-pressed={isSelected}
                  disabled={isDisabled}
                  title={
                    atLimit
                      ? "Maximum 4 providers can be compared at once"
                      : p.reason
                  }
                  className={`compare-provider-chip ${
                    isSelected ? "is-selected" : ""
                  } ${p.disabled ? "is-disabled" : ""}`}
                  onClick={() => toggleProvider(p.id)}
                >
                  <ProviderIcon providerId={p.id} size={14} />
                  <span className="compare-provider-chip-label">{p.label}</span>
                  {p.badgeText && (
                    <span className={`compare-provider-badge is-${p.badge}`}>
                      {p.badgeText}
                    </span>
                  )}
                </button>
              );
            })}
          </div>
        </section>

        <section className="compare-composer" aria-label="Comparison prompt">
          <textarea
            className="compare-prompt-input"
            rows={3}
            value={prompt}
            onChange={(e) => setPrompt(e.target.value)}
            onKeyDown={handlePromptKeyDown}
            placeholder={`Type a single prompt to send to all selected providers… (${MOD_KEY}↵ to compare)`}
            disabled={!isTauri || isComparing}
          />
          <div className="compare-actions">
            <span className="compare-shortcut-hint">
              {selectedIds.length >= MIN_COMPARE_PROVIDERS
                ? `Comparing ${selectedIds.length} providers · ${MOD_KEY}↵ to run`
                : `Pick ${MIN_COMPARE_PROVIDERS}–${MAX_COMPARE_PROVIDERS} providers to start`}
            </span>
            <div className="compare-action-btns">
              {results.length > 0 && !isComparing && (
                <button
                  type="button"
                  className="btn"
                  onClick={() => {
                    setResults([]);
                    setLastPrompt("");
                    setError(null);
                  }}
                >
                  Clear Results
                </button>
              )}
              <button
                type="button"
                className="btn btn-primary"
                onClick={() => void handleRunCompare()}
                disabled={!canCompare}
              >
                {isComparing
                  ? `Comparing ${selectedIds.length}…`
                  : "Compare"}
              </button>
            </div>
          </div>
        </section>

        {error && (
          <div className="banner is-error" role="alert">
            <div className="banner-text">
              <span className="banner-title">Comparison failed</span>
              <span className="banner-sub">{error}</span>
            </div>
            <button
              type="button"
              className="btn"
              onClick={() => setError(null)}
            >
              Dismiss
            </button>
          </div>
        )}

        {isComparing ? (
          <div className={`compare-grid is-cols-${gridCols}`}>
            {selectedIds.map((id) => (
              <article key={id} className="compare-card is-loading">
                <div className="compare-card-header">
                  <div className="compare-card-title">
                    <ProviderIcon providerId={id} size={15} />
                    <span className="compare-card-provider">
                      {labelById.get(id) ?? id}
                    </span>
                  </div>
                  <span className="pill is-muted">Running…</span>
                </div>
                <div className="compare-card-body">
                  <div className="chat-thinking-row">
                    <span className="chat-thinking-dots" aria-hidden="true">
                      <span />
                      <span />
                      <span />
                    </span>
                    <span className="chat-thinking-label">
                      Waiting for response…
                    </span>
                  </div>
                </div>
              </article>
            ))}
          </div>
        ) : results.length > 0 ? (
          <div className={`compare-grid is-cols-${gridCols}`}>
            {results.map((res) => {
              const displayLabel = labelById.get(res.provider) ?? res.provider;
              const isCopied = copiedProvider === res.provider;
              const totalTokens = res.metrics
                ? res.metrics.prompt_tokens + res.metrics.output_tokens
                : 0;

              return (
                <article
                  key={res.provider}
                  className={`compare-card ${res.error ? "is-error" : ""}`}
                >
                  <header className="compare-card-header">
                    <div className="compare-card-identity">
                      <div className="compare-card-title">
                        <ProviderIcon providerId={res.provider} size={15} />
                        <span className="compare-card-provider">
                          {displayLabel}
                        </span>
                      </div>
                      <span className="compare-card-model" title={res.model}>
                        {res.model || "auto"}
                      </span>
                    </div>

                    <div className="compare-card-metrics">
                      <span className="compare-metric-pill" title="Latency">
                        {res.latency_ms}ms
                      </span>
                      {res.metrics && (
                        <span
                          className="compare-metric-pill"
                          title={`Tokens: ${totalTokens}`}
                        >
                          {formatTokens(totalTokens)} tok
                        </span>
                      )}
                      {res.metrics?.estimated_cost_usd !== undefined && (
                        <span
                          className="compare-metric-pill"
                          title="Estimated cost"
                        >
                          {formatCostUsd(res.metrics.estimated_cost_usd)}
                        </span>
                      )}
                    </div>
                  </header>

                  {res.redactions > 0 && (
                    <div className="compare-card-redaction">
                      <span
                        className="privacy-redaction-pill"
                        role="status"
                        title="Sensitive secrets were redacted locally before sending"
                      >
                        <Icon name="shield" size={13} />
                        <span>
                          {res.redactions}{" "}
                          {res.redactions === 1 ? "secret" : "secrets"} redacted
                        </span>
                      </span>
                    </div>
                  )}

                  <div className="compare-card-body">
                    {res.error ? (
                      <div className="compare-card-error" role="alert">
                        {res.error}
                      </div>
                    ) : (
                      <div className="compare-card-prose">
                        <MarkdownRenderer content={res.text} />
                      </div>
                    )}
                  </div>

                  <footer className="compare-card-footer">
                    <button
                      type="button"
                      className="btn compare-card-btn"
                      onClick={() => void handleCopy(res.provider, res.text)}
                      disabled={Boolean(res.error) || res.text.length === 0}
                    >
                      {isCopied ? (
                        <>
                          <Icon name="check" size={13} /> Copied
                        </>
                      ) : (
                        "Copy"
                      )}
                    </button>
                    <button
                      type="button"
                      className="btn btn-primary compare-continue-btn"
                      disabled={Boolean(res.error) || res.text.length === 0}
                      onClick={() =>
                        onContinueInChat(
                          res.provider,
                          lastPrompt || prompt.trim(),
                          res.text,
                          res
                        )
                      }
                    >
                      Continue in Chat <Icon name="arrow-right" size={13} />
                    </button>
                  </footer>
                </article>
              );
            })}
          </div>
        ) : (
          <div className="compare-empty">
            <div className="compare-empty-icon" aria-hidden="true">
              <svg
                width="26"
                height="26"
                viewBox="0 0 16 16"
                fill="none"
                stroke="currentColor"
                strokeWidth="1.4"
                strokeLinecap="round"
                strokeLinejoin="round"
              >
                <rect x="1.75" y="2.25" width="5.25" height="11.5" rx="1.25" />
                <rect x="9" y="2.25" width="5.25" height="11.5" rx="1.25" />
              </svg>
            </div>
            <h2 className="compare-empty-title">Side-by-side comparison</h2>
            <p className="compare-empty-desc">
              Choose 2–4 providers above, enter a prompt, and compare quality,
              speed, and cost in a single run.
            </p>
          </div>
        )}
      </div>
    </div>
  );
}
