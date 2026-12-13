import { useEffect, useMemo, useRef, useState, type CSSProperties } from "react";
import { Icon } from "./Icon";
import { useFloatingMenu } from "./useFloatingMenu";

export const EFFORT_LEVELS = [
  { value: null, label: "Auto", fullLabel: "Auto" },
  { value: "low", label: "Low", fullLabel: "Low" },
  { value: "medium", label: "Med", fullLabel: "Medium" },
  { value: "high", label: "High", fullLabel: "High" },
  { value: "xhigh", label: "XHigh", fullLabel: "XHigh" },
  { value: "max", label: "Max", fullLabel: "Max" },
] as const;

export const EFFORT_TIER_ORDER = ["low", "medium", "high", "xhigh", "max"] as const;
export type EffortTier = (typeof EFFORT_TIER_ORDER)[number];

const EFFORT_TIER_META: Record<EffortTier, { label: string; fullLabel: string }> = {
  low: { label: "Low", fullLabel: "Low" },
  medium: { label: "Med", fullLabel: "Medium" },
  high: { label: "High", fullLabel: "High" },
  xhigh: { label: "XHigh", fullLabel: "XHigh" },
  max: { label: "Max", fullLabel: "Max" },
};

const VARIANT_SUFFIX_RE = /^(.+)-(low|medium|high|xhigh|max)$/i;

const KNOWN_TOKENS: Record<string, string> = {
  auto: "Auto",
  gpt: "GPT",
  ai: "AI",
  llm: "LLM",
  vl: "VL",
  openai: "OpenAI",
  xai: "xAI",
  deepseek: "DeepSeek",
  openrouter: "OpenRouter",
  github: "GitHub",
  copilot: "Copilot",
  anthropic: "Anthropic",
  google: "Google",
  gemini: "Gemini",
  claude: "Claude",
  opus: "Opus",
  sonnet: "Sonnet",
  haiku: "Haiku",
  codex: "Codex",
  llama: "Llama",
  qwen: "Qwen",
  gemma: "Gemma",
  mistral: "Mistral",
  grok: "Grok",
  pro: "Pro",
  flash: "Flash",
  mini: "Mini",
  nano: "Nano",
  lite: "Lite",
  turbo: "Turbo",
  preview: "Preview",
  thinking: "Thinking",
  coder: "Coder",
  instruct: "Instruct",
  chat: "Chat",
};

function formatToken(token: string): string {
  if (!token) return "";
  const lower = token.toLowerCase();
  if (KNOWN_TOKENS[lower]) return KNOWN_TOKENS[lower];
  // Keep version numbers or compact model codes like 2.5, 4o, o3, 12b readable
  if (/^\d+(\.\d+)?[a-z]?$/i.test(token)) return token;
  if (/^o\d+$/i.test(token)) return lower;
  return token.charAt(0).toUpperCase() + token.slice(1);
}

function formatModelSegment(segment: string): string {
  const trimmed = segment.trim();
  if (!trimmed) return "";
  if (trimmed.toLowerCase() === "auto") return "Auto";

  // Handle Ollama-style tag suffix (e.g. gemma4:12b, qwen2.5-coder:32b)
  const colonIdx = trimmed.indexOf(":");
  if (colonIdx > 0) {
    const base = trimmed.slice(0, colonIdx);
    const tag = trimmed.slice(colonIdx + 1);
    const formattedBase = formatModelSegment(base);
    if (!tag || tag.toLowerCase() === "latest") return formattedBase;
    return `${formattedBase} · ${tag}`;
  }

  // Collapse short hyphenated version pairs like claude-opus-5-5 -> claude-opus-5.5
  // without touching 4-digit dates like 2025-05-14
  const normalized = trimmed.replace(
    /(^|-)(\d{1,2})-(\d{1,2})(?=-|$)/g,
    "$1$2.$3"
  );

  return normalized
    .split(/[-_]+/)
    .filter(Boolean)
    .map(formatToken)
    .join(" ");
}

export function formatModelDisplayName(modelId: string): string {
  const trimmed = modelId.trim();
  if (!trimmed) return "Auto";
  if (trimmed.toLowerCase() === "auto") return "Auto";

  // OpenCode / OpenRouter provider/model format (e.g. anyapi/anthropic/claude-sonnet-4-5)
  if (trimmed.includes("/")) {
    return trimmed
      .split("/")
      .map((part) => formatModelSegment(part))
      .filter(Boolean)
      .join(" / ");
  }

  return formatModelSegment(trimmed);
}

/** Compact label for the trigger pill: drops leading provider/router prefixes so the
 * actual model name stays visible (e.g. "anyapi/anthropic/claude-sonnet-4-5" -> "Claude Sonnet 4.5"). */
export function formatModelShortName(modelId: string): string {
  const trimmed = modelId.trim();
  if (!trimmed || trimmed.toLowerCase() === "auto") return "Auto";
  const lastSlash = trimmed.lastIndexOf("/");
  const leaf = lastSlash >= 0 && lastSlash < trimmed.length - 1
    ? trimmed.slice(lastSlash + 1)
    : trimmed;
  return formatModelSegment(leaf) || formatModelDisplayName(trimmed);
}

export interface ModelGroup {
  baseId: string;
  displayName: string;
  variants: Partial<Record<EffortTier, string>>;
  isGrouped: boolean;
  /** Exact raw model ID when `isGrouped` is false, or preferred default variant when grouped. */
  defaultVariantId: string;
}

const PREFERRED_DEFAULT_TIERS: readonly EffortTier[] = [
  "medium",
  "high",
  "low",
  "xhigh",
  "max",
];

export function groupModelVariants(models: string[]): ModelGroup[] {
  const deduped: string[] = [];
  const seen = new Set<string>();
  for (const raw of models) {
    const id = raw.trim();
    if (!id || seen.has(id)) continue;
    seen.add(id);
    deduped.push(id);
  }

  // Pass 1: collect candidate effort variants per baseId
  const variantBuckets = new Map<string, Partial<Record<EffortTier, string>>>();
  for (const id of deduped) {
    const match = VARIANT_SUFFIX_RE.exec(id);
    if (!match) continue;
    const baseId = match[1];
    const tier = match[2].toLowerCase() as EffortTier;
    let bucket = variantBuckets.get(baseId);
    if (!bucket) {
      bucket = {};
      variantBuckets.set(baseId, bucket);
    }
    if (!bucket[tier]) {
      bucket[tier] = id;
    }
  }

  // Pass 2: emit groups in original order of first appearance
  const groups: ModelGroup[] = [];
  const emittedBases = new Set<string>();

  for (const id of deduped) {
    const match = VARIANT_SUFFIX_RE.exec(id);
    const baseId = match?.[1];
    const bucket = baseId ? variantBuckets.get(baseId) : undefined;
    const tierCount = bucket ? Object.keys(bucket).length : 0;

    if (baseId && bucket && tierCount >= 2) {
      if (emittedBases.has(baseId)) continue;
      emittedBases.add(baseId);

      // Order variants canonically (low -> medium -> high -> xhigh -> max)
      const orderedVariants: Partial<Record<EffortTier, string>> = {};
      for (const tier of EFFORT_TIER_ORDER) {
        if (bucket[tier]) orderedVariants[tier] = bucket[tier];
      }

      const defaultVariantId =
        PREFERRED_DEFAULT_TIERS.map((t) => orderedVariants[t]).find(Boolean) ??
        id;

      groups.push({
        baseId,
        displayName: formatModelDisplayName(baseId),
        variants: orderedVariants,
        isGrouped: true,
        defaultVariantId,
      });
    } else {
      groups.push({
        baseId: id,
        displayName: formatModelDisplayName(id),
        variants: {},
        isGrouped: false,
        defaultVariantId: id,
      });
    }
  }

  return groups;
}

interface ModelPickerProps {
  models: string[];
  value: string;
  disabled?: boolean;
  onChange: (model: string) => void;
  effort?: string | null;
  onEffortChange?: (effort: string | null) => void;
  showEffort?: boolean;
}

function ModelIcon({ size = 13 }: { size?: number }) {
  return (
    <svg
      width={size}
      height={size}
      viewBox="0 0 16 16"
      fill="none"
      className="model-svg"
      aria-hidden="true"
    >
      <rect
        x="3.2"
        y="3.2"
        width="9.6"
        height="9.6"
        rx="2"
        stroke="currentColor"
        strokeWidth="1.35"
      />
      <rect x="6" y="6" width="4" height="4" rx="0.8" fill="currentColor" />
      <path
        d="M6 1.5V3.2M10 1.5V3.2M6 12.8V14.5M10 12.8V14.5M1.5 6H3.2M1.5 10H3.2M12.8 6H14.5M12.8 10H14.5"
        stroke="currentColor"
        strokeWidth="1.25"
        strokeLinecap="round"
      />
    </svg>
  );
}

interface SliderStop {
  key: string;
  label: string;
  fullLabel: string;
  value: string | null;
}

export function ModelPicker({
  models,
  value,
  disabled,
  onChange,
  effort,
  onEffortChange,
  showEffort,
}: ModelPickerProps) {
  const [filter, setFilter] = useState("");
  const [customOpen, setCustomOpen] = useState(false);
  const [customDraft, setCustomDraft] = useState("");
  const searchInputRef = useRef<HTMLInputElement | null>(null);
  const customInputRef = useRef<HTMLInputElement | null>(null);

  const allModels = useMemo(() => {
    const trimmed = value.trim();
    if (trimmed && !models.includes(trimmed)) {
      return [trimmed, ...models];
    }
    return models.length > 0 ? models : ["auto"];
  }, [models, value]);

  const groups = useMemo(() => groupModelVariants(allModels), [allModels]);

  // Identify active group and whether the current value is a grouped effort variant
  const { activeGroup, activeVariantTier } = useMemo(() => {
    const trimmed = value.trim() || "auto";
    for (const group of groups) {
      if (group.isGrouped) {
        for (const tier of EFFORT_TIER_ORDER) {
          if (group.variants[tier] === trimmed) {
            return { activeGroup: group, activeVariantTier: tier };
          }
        }
      } else if (group.baseId === trimmed) {
        return { activeGroup: group, activeVariantTier: null };
      }
    }
    return {
      activeGroup: groups[0] ?? null,
      activeVariantTier: null as EffortTier | null,
    };
  }, [groups, value]);

  const isGroupedActive = Boolean(activeGroup?.isGrouped && activeVariantTier);
  const hasExternalEffort = Boolean(onEffortChange) && showEffort !== false;
  const showEffortPanel = isGroupedActive || hasExternalEffort;

  const { open, setOpen, containerRef, triggerRef, menuRef, menuStyle, renderMenu } =
    useFloatingMenu({ minWidth: 310, maxHeight: showEffortPanel ? 460 : 380 });

  // Unified slider stops: variant stops for grouped models, EFFORT_LEVELS for single models
  const sliderStops: SliderStop[] = useMemo(() => {
    if (isGroupedActive && activeGroup) {
      return EFFORT_TIER_ORDER.filter((tier) => Boolean(activeGroup.variants[tier])).map(
        (tier) => ({
          key: tier,
          label: EFFORT_TIER_META[tier].label,
          fullLabel: EFFORT_TIER_META[tier].fullLabel,
          value: activeGroup.variants[tier]!,
        })
      );
    }
    return EFFORT_LEVELS.map((lvl) => ({
      key: lvl.value ?? "auto",
      label: lvl.label,
      fullLabel: lvl.fullLabel,
      value: lvl.value,
    }));
  }, [isGroupedActive, activeGroup]);

  const activeSliderIndex = useMemo(() => {
    if (isGroupedActive && activeVariantTier) {
      const idx = sliderStops.findIndex((s) => s.key === activeVariantTier);
      return idx >= 0 ? idx : 0;
    }
    if (!effort) return 0;
    const normalized = effort.trim().toLowerCase();
    const idx = sliderStops.findIndex((s) => s.value === normalized);
    return idx >= 0 ? idx : 0;
  }, [isGroupedActive, activeVariantTier, effort, sliderStops]);

  const activeStop = sliderStops[activeSliderIndex] ?? sliderStops[0];

  // Trigger display: full name for tooltip, compact model leaf for the pill so long
  // OpenCode prefixes like "anyapi/anthropic/..." don't crowd out the actual model name.
  const triggerDisplayName = activeGroup
    ? activeGroup.displayName
    : formatModelDisplayName(value || "auto");
  const triggerPillLabel = formatModelShortName(
    activeGroup ? activeGroup.baseId : value || "auto"
  );

  const triggerEffortChip = useMemo(() => {
    if (isGroupedActive && activeVariantTier) {
      return EFFORT_TIER_META[activeVariantTier].label;
    }
    if (!effort) return null;
    const normalized = effort.trim().toLowerCase();
    return (
      EFFORT_LEVELS.find((lvl) => lvl.value === normalized)?.label ?? effort
    );
  }, [isGroupedActive, activeVariantTier, effort]);

  const triggerEffortFullLabel = useMemo(() => {
    if (isGroupedActive && activeVariantTier) {
      return EFFORT_TIER_META[activeVariantTier].fullLabel;
    }
    if (!effort) return null;
    const normalized = effort.trim().toLowerCase();
    return (
      EFFORT_LEVELS.find((lvl) => lvl.value === normalized)?.fullLabel ?? effort
    );
  }, [isGroupedActive, activeVariantTier, effort]);

  useEffect(() => {
    if (!open) {
      setFilter("");
      setCustomDraft("");
      setCustomOpen(false);
      return;
    }
    const t = window.setTimeout(() => searchInputRef.current?.focus(), 0);
    return () => window.clearTimeout(t);
  }, [open]);

  useEffect(() => {
    if (!customOpen) return;
    const t = window.setTimeout(() => customInputRef.current?.focus(), 0);
    return () => window.clearTimeout(t);
  }, [customOpen]);

  const filteredGroups = useMemo(() => {
    const q = filter.trim().toLowerCase();
    if (!q) return groups;
    return groups.filter((group) => {
      if (group.displayName.toLowerCase().includes(q)) return true;
      if (group.baseId.toLowerCase().includes(q)) return true;
      return Object.values(group.variants).some((rawId) =>
        rawId?.toLowerCase().includes(q)
      );
    });
  }, [groups, filter]);

  const showSearch = groups.length > 5;

  const handleSelectGroup = (group: ModelGroup) => {
    if (group.isGrouped) {
      // Preserve current effort tier if the target model supports it
      const preferredTier = (
        activeVariantTier ?? (effort ? effort.trim().toLowerCase() : null)
      ) as EffortTier | null;
      const targetId =
        (preferredTier && group.variants[preferredTier]) ||
        group.defaultVariantId;
      onChange(targetId);
      onEffortChange?.(null);
    } else {
      onChange(group.defaultVariantId);
    }
    setOpen(false);
  };

  const handleSelectStop = (stop: SliderStop) => {
    if (isGroupedActive) {
      if (stop.value) {
        onChange(stop.value);
        onEffortChange?.(null);
      }
    } else {
      onEffortChange?.(stop.value);
    }
  };

  const applyCustom = () => {
    const trimmed = customDraft.trim();
    if (!trimmed) return;
    onChange(trimmed);
    if (VARIANT_SUFFIX_RE.test(trimmed)) {
      onEffortChange?.(null);
    }
    setCustomDraft("");
    setCustomOpen(false);
    setOpen(false);
  };

  const sliderMax = Math.max(1, sliderStops.length - 1);
  const sliderPct =
    sliderStops.length > 1 ? (activeSliderIndex / sliderMax) * 100 : 100;

  return (
    <div className="provider-picker model-picker" ref={containerRef}>
      <button
        ref={triggerRef}
        type="button"
        className={`provider-trigger model-trigger ${open ? "is-open" : ""}`}
        disabled={disabled}
        onClick={() => setOpen((prev) => !prev)}
        aria-haspopup="listbox"
        aria-expanded={open}
        title={
          triggerEffortFullLabel
            ? `Model: ${triggerDisplayName} (${value}) · Effort: ${triggerEffortFullLabel}`
            : `Model: ${value || "auto"}`
        }
      >
        <ModelIcon size={13} />
        <span className="provider-trigger-label model-trigger-label">
          {triggerPillLabel}
        </span>
        {triggerEffortChip && (
          <span className="model-effort-chip">{triggerEffortChip}</span>
        )}
        <span className="provider-chevron" aria-hidden="true">
          <Icon name="chevron-down" size={12} />
        </span>
      </button>

      {renderMenu(
        <div
          ref={menuRef}
          className="provider-menu model-menu mp-popover"
          role="listbox"
          aria-label="Models"
          style={menuStyle ?? undefined}
        >
          {showSearch && (
            <div className="mp-search-wrap">
              <Icon name="search" size={13} className="mp-search-icon" />
              <input
                ref={searchInputRef}
                type="text"
                className="mp-search-input"
                value={filter}
                onChange={(e) => setFilter(e.target.value)}
                placeholder="Search models…"
                aria-label="Search models"
              />
              {filter.length > 0 && (
                <button
                  type="button"
                  className="mp-search-clear"
                  onClick={() => {
                    setFilter("");
                    searchInputRef.current?.focus();
                  }}
                  aria-label="Clear search"
                >
                  <Icon name="x" size={12} />
                </button>
              )}
            </div>
          )}

          <div className="mp-list">
            {filteredGroups.length === 0 ? (
              <div className="mp-empty">No matching models</div>
            ) : (
              filteredGroups.map((group) => {
                const isSelected = activeGroup?.baseId === group.baseId;
                const isAuto = !group.isGrouped && group.baseId === "auto";
                const variantCount = Object.keys(group.variants).length;
                const subtitle = isAuto
                  ? "default"
                  : group.isGrouped
                    ? `${group.baseId} · ${variantCount} levels`
                    : group.baseId;

                return (
                  <button
                    key={group.baseId}
                    type="button"
                    role="option"
                    aria-selected={isSelected}
                    className={`mp-row ${isSelected ? "is-selected" : ""}`}
                    onClick={() => handleSelectGroup(group)}
                  >
                    <span className="mp-row-main">
                      <span className="mp-row-title">{group.displayName}</span>
                      <span className="mp-row-sub">{subtitle}</span>
                    </span>
                    {isSelected && (
                      <span className="mp-row-check" aria-hidden="true">
                        <Icon name="check" size={14} />
                      </span>
                    )}
                  </button>
                );
              })
            )}
          </div>

          {showEffortPanel && sliderStops.length > 1 && (
            <div className="mp-effort-panel">
              <div className="mp-effort-header">
                <span className="mp-effort-title">Thinking Effort</span>
                <span
                  className={`mp-effort-pill ${
                    isGroupedActive || activeSliderIndex > 0 ? "is-active" : ""
                  }`}
                >
                  {activeStop?.fullLabel ?? "Auto"}
                </span>
              </div>
              <div className="mp-effort-track-wrap">
                <input
                  type="range"
                  min={0}
                  max={sliderMax}
                  step={1}
                  value={activeSliderIndex}
                  className="mp-effort-slider"
                  style={{ "--effort-pct": `${sliderPct}%` } as CSSProperties}
                  aria-label="Thinking Effort"
                  aria-valuetext={activeStop?.fullLabel ?? "Auto"}
                  onChange={(e) => {
                    const idx = Number(e.target.value);
                    const nextStop = sliderStops[idx];
                    if (nextStop) handleSelectStop(nextStop);
                  }}
                />
              </div>
              <div
                className="mp-effort-ticks"
                role="group"
                aria-label="Thinking effort levels"
              >
                {sliderStops.map((stop, idx) => {
                  const isActive = idx === activeSliderIndex;
                  return (
                    <button
                      key={stop.key}
                      type="button"
                      className={`mp-effort-tick ${isActive ? "is-active" : ""}`}
                      aria-pressed={isActive}
                      onClick={() => handleSelectStop(stop)}
                    >
                      {stop.label}
                    </button>
                  );
                })}
              </div>
            </div>
          )}

          <div className="mp-footer">
            {customOpen ? (
              <div className="mp-custom-row">
                <input
                  ref={customInputRef}
                  type="text"
                  className="mp-custom-input"
                  value={customDraft}
                  onChange={(e) => setCustomDraft(e.target.value)}
                  onKeyDown={(e) => {
                    if (e.key === "Enter") {
                      e.preventDefault();
                      applyCustom();
                    } else if (e.key === "Escape") {
                      e.preventDefault();
                      setCustomOpen(false);
                      setCustomDraft("");
                    }
                  }}
                  placeholder="Custom model ID…"
                  aria-label="Custom model ID"
                />
                <button
                  type="button"
                  className="mp-custom-apply"
                  onClick={applyCustom}
                  disabled={customDraft.trim().length === 0}
                >
                  Use
                </button>
                <button
                  type="button"
                  className="mp-custom-cancel"
                  onClick={() => {
                    setCustomOpen(false);
                    setCustomDraft("");
                  }}
                  aria-label="Cancel custom model"
                >
                  <Icon name="x" size={12} />
                </button>
              </div>
            ) : (
              <button
                type="button"
                className="mp-custom-toggle"
                onClick={() => setCustomOpen(true)}
              >
                <Icon name="plus" size={12} />
                <span>Custom model ID</span>
              </button>
            )}
          </div>
        </div>
      )}
    </div>
  );
}
