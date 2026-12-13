import { ProviderChips, ProviderSelect, Segmented, type ProviderOption } from "./SettingsControls";
import { confirmDialog } from "./ConfirmDialog";
import { PermissionRules } from "./PermissionRules";
import {
  useCallback,
  useEffect,
  useMemo,
  useRef,
  useState,
  type ChangeEvent,
} from "react";
import {
  deleteTheme,
  formatIpcError,
  getConfig,
  listBuiltinThemeIds,
  listProviderModels,
  resetTheme,
  saveConfig,
  saveTheme,
} from "../ipc";
import {
  applyThemeToDocument,
  contrastRatio,
  FALLBACK_THEMES,
  formatBackgroundImageCss,
  hexToRgba,
  invalidThemeTokens,
  isValidCssColor,
  normalizeHexForColorInput,
  sanitizeThemeId,
} from "../theme";
import { ModelPicker } from "./ModelPicker";
import { ProviderIcon } from "./ProviderPicker";
import type {
  ApiProviderStatusDto,
  AppInfoDto,
  ConfigDto,
  ProfileConfigDto,
  ProviderSettings,
  ThemeDefinition,
  ThemeTokens,
  UiSettings,
} from "../types";
import { UI_SCALES } from "../types";
import { REDUCED_TRANSPARENCY_QUERY, useMediaQuery } from "../useMediaQuery";
import { Icon, type IconName } from "./Icon";

type SettingsSubTab = "general" | "appearance" | "profiles" | "providers" | "permissions";

interface SettingsViewProps {
  isTauri: boolean;
  homeDir: string;
  apiProviders: ApiProviderStatusDto[];
  themes: ThemeDefinition[];
  activeThemeId: string;
  onSelectTheme: (theme: ThemeDefinition) => void;
  onThemesUpdated: (themes: ThemeDefinition[], nextActiveId?: string) => void;
  onSaved: (info: AppInfoDto) => void;
  /** reports unsaved config edits or an unsaved theme preview, so closing can ask first */
  onDirtyChange?: (dirty: boolean) => void;
  /** `[ui]` settings: saved as soon as they change */
  uiSettings: UiSettings;
  systemDark: boolean;
  onUiSettingsChange: (next: UiSettings) => void;
}

type ProviderField =
  | "api_key_env"
  | "base_url"
  | "default_model"
  | "effort"
  | "timeout_secs";

interface ProviderCardSpec {
  id: string;
  label: string;
  kind: "cli" | "local" | "api";
  fields: ProviderField[];
  baseUrlLabel?: string;
  baseUrlPlaceholder?: string;
  modelPlaceholder?: string;
  defaultApiKeyEnv?: string;
}

const PROVIDER_CARDS: ProviderCardSpec[] = [
  {
    id: "agy-cli",
    label: "Antigravity CLI",
    kind: "cli",
    fields: ["default_model", "effort", "timeout_secs"],
    modelPlaceholder: "auto",
  },
  {
    id: "claude-code",
    label: "Claude Code",
    kind: "cli",
    fields: ["default_model", "effort", "timeout_secs"],
    modelPlaceholder: "claude-sonnet-4-6",
  },
  {
    id: "opencode",
    label: "OpenCode",
    kind: "cli",
    fields: ["default_model", "timeout_secs"],
    modelPlaceholder: "auto",
  },
  {
    id: "gemini-cli",
    label: "Gemini CLI",
    kind: "cli",
    fields: ["default_model", "timeout_secs"],
    modelPlaceholder: "gemini-2.5-pro",
  },
  {
    id: "ollama",
    label: "Ollama",
    kind: "local",
    fields: ["base_url", "default_model", "timeout_secs"],
    baseUrlLabel: "Host",
    baseUrlPlaceholder: "http://localhost:11434",
    modelPlaceholder: "qwen2.5-coder:7b",
  },
  {
    id: "gemini",
    label: "Gemini API",
    kind: "api",
    fields: ["api_key_env", "base_url", "default_model", "timeout_secs"],
    baseUrlLabel: "Base URL (optional)",
    baseUrlPlaceholder: "https://generativelanguage.googleapis.com",
    modelPlaceholder: "gemini-2.5-flash",
    defaultApiKeyEnv: "GEMINI_API_KEY",
  },
  {
    id: "anthropic",
    label: "Anthropic API",
    kind: "api",
    fields: ["api_key_env", "base_url", "default_model", "timeout_secs"],
    baseUrlLabel: "Base URL (optional)",
    baseUrlPlaceholder: "https://api.anthropic.com",
    modelPlaceholder: "claude-sonnet-4-6",
    defaultApiKeyEnv: "ANTHROPIC_API_KEY",
  },
  {
    id: "openai",
    label: "OpenAI API",
    kind: "api",
    fields: ["api_key_env", "base_url", "default_model", "timeout_secs"],
    baseUrlLabel: "Base URL (optional)",
    baseUrlPlaceholder: "https://api.openai.com/v1",
    modelPlaceholder: "gpt-4o",
    defaultApiKeyEnv: "OPENAI_API_KEY",
  },
];


const EFFORT_LEVELS = ["none", "low", "medium", "high", "xhigh", "max"] as const;

const PROFILE_ORDER = ["personal", "company", "study"];

type ColorTokenKey =
  | "bg_app"
  | "bg_sidebar"
  | "bg_surface"
  | "bg_input"
  | "bg_hover"
  | "text_primary"
  | "text_secondary"
  | "text_muted"
  | "border_subtle"
  | "border_default"
  | "accent";

const COLOR_TOKEN_FIELDS: { key: ColorTokenKey; label: string }[] = [
  { key: "bg_app", label: "App Background" },
  { key: "bg_sidebar", label: "Sidebar" },
  { key: "bg_surface", label: "Surface" },
  { key: "bg_input", label: "Input" },
  { key: "bg_hover", label: "Hover Surface" },
  { key: "text_primary", label: "Primary Text" },
  { key: "text_secondary", label: "Secondary Text" },
  { key: "text_muted", label: "Muted Text" },
  { key: "border_subtle", label: "Subtle Border" },
  { key: "border_default", label: "Border" },
  { key: "accent", label: "Accent" },
];

interface WallpaperPreset {
  id: string;
  label: string;
  value: string | null;
}

const WALLPAPER_PRESETS: WallpaperPreset[] = [
  {
    id: "aurora",
    label: "Aurora",
    value:
      "radial-gradient(circle at 18% 20%, rgba(99, 102, 241, 0.34), transparent 48%), radial-gradient(circle at 82% 78%, rgba(45, 212, 191, 0.24), transparent 50%), linear-gradient(135deg, #0b0f1a 0%, #111827 55%, #0c1424 100%)",
  },
  {
    id: "midnight-glow",
    label: "Midnight Glow",
    value:
      "radial-gradient(circle at 24% 16%, rgba(56, 189, 248, 0.28), transparent 45%), radial-gradient(circle at 80% 84%, rgba(139, 92, 246, 0.28), transparent 50%), linear-gradient(160deg, #090d16 0%, #111827 60%, #0f172a 100%)",
  },
  {
    id: "warm-dusk",
    label: "Warm Dusk",
    value:
      "radial-gradient(circle at 20% 25%, rgba(251, 146, 60, 0.26), transparent 48%), radial-gradient(circle at 85% 75%, rgba(244, 63, 94, 0.22), transparent 50%), linear-gradient(135deg, #161114 0%, #1f171b 55%, #120f14 100%)",
  },
  {
    id: "none",
    label: "None",
    value: null,
  },
];

/**
 * Quick accent choices, one shade per theme mode: each reaches 4.5:1 on the built-in
 * backgrounds of its mode (a light theme needs darker accents than a dark one).
 * Any color is still possible with the + picker, which shows its contrast.
 */
const ACCENT_PRESETS: { name: string; dark: string; light: string }[] = [
  { name: "Slate", dark: "#8fa8c8", light: "#5d6d82" },
  { name: "Clay", dark: "#d97757", light: "#9e5740" },
  { name: "Amber", dark: "#e0b341", light: "#826826" },
  { name: "Green", dark: "#58a678", light: "#3e7655" },
  { name: "Blue", dark: "#6189ff", light: "#4064cf" },
  { name: "Violet", dark: "#a175ff", light: "#7a55c9" },
  { name: "Rose", dark: "#e26590", light: "#ac486a" },
];

const CONTENT_WIDTH_HINT: Record<UiSettings["content_width"], string> = {
  comfortable: "Up to 1040px: easiest to read.",
  wide: "Up to 1440px: more room for tables and code.",
  full: "The whole window: long lines get harder to read.",
};

/** Below this surface opacity, text over a busy background gets hard to read */
const LOW_SURFACE_OPACITY = 60;

/** Profile names become folder names under ~/.omegaz/profiles */
const PROFILE_NAME_RE = /^[a-z0-9][a-z0-9_-]{0,31}$/;

/** Mirrors DEFAULT_STRICT_PROVIDERS in crates/omegaz-core/src/privacy.rs */
const DEFAULT_STRICT_PROVIDERS = ["ollama", "agy-cli", "claude-code", "gemini-cli", "opencode"];

const IS_MAC = typeof navigator !== "undefined" && /Mac|iPhone|iPad/.test(navigator.platform);
const MOD = IS_MAC ? "⌘" : "Ctrl+";

const SHORTCUTS: { keys: string; what: string }[] = [
  { keys: `${MOD}K`, what: "Quick Ask" },
  { keys: `${MOD}B`, what: "Show or hide the sidebar" },
  { keys: `${MOD},`, what: "Open or close Settings" },
  { keys: "Esc", what: "Stop a running chat turn (from the message box)" },
  { keys: `${IS_MAC ? "⌘" : "Ctrl+"}Enter`, what: "Allow a permission request" },
  { keys: "Esc", what: "Deny a permission request" },
  { keys: `${IS_MAC ? "⌥" : "Alt+"}↑ / ↓`, what: "Move a step while editing a Cowork plan" },
];

const RAIL_ITEMS: { id: SettingsSubTab; label: string; icon: IconName }[] = [
  { id: "general", label: "General", icon: "settings-2" },
  { id: "appearance", label: "Appearance", icon: "palette" },
  { id: "profiles", label: "Profiles", icon: "user" },
  { id: "providers", label: "Providers", icon: "sliders" },
  { id: "permissions", label: "Permissions", icon: "shield" },
];

/** A theme ID from a name, unique among `taken` */
function uniqueThemeId(name: string, taken: string[]): string {
  const base = sanitizeThemeId(name) || "custom-theme";
  let id = base;
  let n = 2;
  while (taken.includes(id)) {
    id = `${base}-${n}`;
    n += 1;
  }
  return id;
}

const MAX_WALLPAPER_WIDTH = 1920;
const WALLPAPER_JPEG_QUALITY = 0.82;

function downscaleImageToDataUrl(file: File): Promise<string> {
  return new Promise((resolve, reject) => {
    const objectUrl = URL.createObjectURL(file);
    const img = new Image();
    img.onload = () => {
      try {
        const scale =
          img.naturalWidth > MAX_WALLPAPER_WIDTH
            ? MAX_WALLPAPER_WIDTH / img.naturalWidth
            : 1;
        const targetWidth = Math.max(1, Math.round(img.naturalWidth * scale));
        const targetHeight = Math.max(1, Math.round(img.naturalHeight * scale));
        const canvas = document.createElement("canvas");
        canvas.width = targetWidth;
        canvas.height = targetHeight;
        const ctx = canvas.getContext("2d");
        if (!ctx) {
          reject(new Error("Canvas 2D context unavailable"));
          return;
        }
        ctx.drawImage(img, 0, 0, targetWidth, targetHeight);
        const dataUrl = canvas.toDataURL("image/jpeg", WALLPAPER_JPEG_QUALITY);
        resolve(dataUrl);
      } catch (err) {
        reject(err);
      } finally {
        URL.revokeObjectURL(objectUrl);
      }
    };
    img.onerror = () => {
      URL.revokeObjectURL(objectUrl);
      reject(new Error("Failed to decode selected image"));
    };
    img.src = objectUrl;
  });
}

function cloneTheme(theme: ThemeDefinition): ThemeDefinition {
  return {
    ...theme,
    tokens: { ...theme.tokens },
  };
}

function sortProfileNames(names: string[]): string[] {
  return [...names].sort((a, b) => {
    const ia = PROFILE_ORDER.indexOf(a);
    const ib = PROFILE_ORDER.indexOf(b);
    if (ia !== -1 && ib !== -1) return ia - ib;
    if (ia !== -1) return -1;
    if (ib !== -1) return 1;
    return a.localeCompare(b);
  });
}

function normalizeOptionalString(val?: string | null): string | null {
  if (val == null) return null;
  const trimmed = val.trim();
  return trimmed.length > 0 ? trimmed : null;
}

function parseCommaList(raw: string): string[] {
  return raw
    .split(",")
    .map((item) => item.trim())
    .filter((item) => item.length > 0);
}

export function SettingsView({
  isTauri,
  homeDir,
  apiProviders,
  themes,
  activeThemeId,
  onSelectTheme,
  onThemesUpdated,
  onSaved,
  onDirtyChange,
  uiSettings,
  systemDark,
  onUiSettingsChange,
}: SettingsViewProps) {
  const [subTab, setSubTab] = useState<SettingsSubTab>("appearance");
  const [appVersion, setAppVersion] = useState<string | null>(null);
  useEffect(() => {
    if (!isTauri) return;
    import("@tauri-apps/api/app")
      .then(({ getVersion }) => getVersion())
      .then(setAppVersion)
      .catch(() => undefined);
  }, [isTauri]);

  const [draft, setDraft] = useState<ConfigDto | null>(null);
  const [allowedDrafts, setAllowedDrafts] = useState<Record<string, string>>(
    {}
  );
  const [isLoading, setIsLoading] = useState(false);
  const [isSaving, setIsSaving] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [savedToast, setSavedToast] = useState<string | null>(null);
  // the config as last loaded / saved, to show the save bar only when something changed
  const [savedSnapshot, setSavedSnapshot] = useState<string | null>(null);

  const activeTheme = useMemo(
    () => themes.find((t) => t.id === activeThemeId) ?? themes[0] ?? null,
    [themes, activeThemeId]
  );

  const [themeDraft, setThemeDraft] = useState<ThemeDefinition | null>(() =>
    activeTheme ? cloneTheme(activeTheme) : null
  );
  const [isPreviewDirty, setIsPreviewDirty] = useState(false);
  // Built-in themes are never overwritten by Save (it saves a copy); Reset brings one back.
  const [builtinIds, setBuiltinIds] = useState<string[]>(() => FALLBACK_THEMES.map((t) => t.id));
  useEffect(() => {
    if (!isTauri) return;
    listBuiltinThemeIds()
      .then(setBuiltinIds)
      .catch(() => undefined);
  }, [isTauri]);
  // the OS asked for less transparency / more contrast: glass is switched off by styles.css
  const glassOverriddenByOs = useMediaQuery(REDUCED_TRANSPARENCY_QUERY);

  /**
   * Where Save will write the draft. A saved custom theme keeps its ID; a new theme gets an
   * ID from its name; a built-in theme is saved as a copy, so the shipped one stays
   * resettable and keeps getting fixes.
   */
  const plannedThemeSave = (draftTheme: ThemeDefinition) => {
    const currentId = sanitizeThemeId(draftTheme.id);
    const savedIds = themes.map((t) => t.id);
    const name = draftTheme.name.trim() || currentId;
    if (builtinIds.includes(currentId)) {
      const builtinName = themes.find((t) => t.id === currentId)?.name;
      const copyName = name === builtinName ? `${name} Custom` : name;
      return { id: uniqueThemeId(copyName, savedIds), name: copyName, isCopyOfBuiltin: true };
    }
    if (savedIds.includes(currentId)) {
      return { id: currentId, name, isCopyOfBuiltin: false };
    }
    return { id: uniqueThemeId(name, savedIds), name, isCopyOfBuiltin: false };
  };
  const [isSavingTheme, setIsSavingTheme] = useState(false);
  const [isDeletingTheme, setIsDeletingTheme] = useState(false);
  const [isProcessingWallpaper, setIsProcessingWallpaper] = useState(false);
  const wallpaperInputRef = useRef<HTMLInputElement | null>(null);

  // Live provider model catalog cache keyed by providerId
  const [modelsByProvider, setModelsByProvider] = useState<
    Record<string, string[]>
  >({});
  const [loadingModelsByProvider, setLoadingModelsByProvider] = useState<
    Record<string, boolean>
  >({});
  const fetchedProvidersRef = useRef<Set<string>>(new Set());

  const ensureProviderModels = useCallback(
    async (providerId: string) => {
      const id = providerId.trim();
      if (!isTauri || !id || fetchedProvidersRef.current.has(id)) return;
      fetchedProvidersRef.current.add(id);
      setLoadingModelsByProvider((prev) => ({ ...prev, [id]: true }));
      try {
        const models = await listProviderModels(id);
        setModelsByProvider((prev) => ({
          ...prev,
          [id]: models.length > 0 ? models : ["auto"],
        }));
      } catch {
        setModelsByProvider((prev) => ({
          ...prev,
          [id]: prev[id] ?? ["auto"],
        }));
      } finally {
        setLoadingModelsByProvider((prev) => ({ ...prev, [id]: false }));
      }
    },
    [isTauri]
  );

  // Fetch models lazily when Providers or Profiles sub-tab is active
  useEffect(() => {
    if (!isTauri) return;
    if (subTab === "providers") {
      for (const spec of PROVIDER_CARDS) {
        void ensureProviderModels(spec.id);
      }
    } else if (subTab === "profiles" && draft) {
      const uniqueProviders = new Set(
        Object.values(draft.profiles)
          .map((p) => p.provider)
          .filter((id) => id.trim().length > 0)
      );
      for (const providerId of uniqueProviders) {
        void ensureProviderModels(providerId);
      }
    }
  }, [subTab, draft, isTauri, ensureProviderModels]);

  // Sync studio draft when themes update from disk (hot-reload) and user isn't editing
  useEffect(() => {
    if (isPreviewDirty) return;
    if (!themeDraft) {
      if (activeTheme) setThemeDraft(cloneTheme(activeTheme));
      return;
    }
    const updated =
      themes.find((t) => t.id === themeDraft.id) ?? activeTheme ?? null;
    if (!updated) return;
    if (JSON.stringify(updated) !== JSON.stringify(themeDraft)) {
      setThemeDraft(cloneTheme(updated));
    }
  }, [themes, activeTheme, isPreviewDirty, themeDraft]);

  // The shown theme changed from outside the editor (OS switched light/dark, a light/dark
  // slot was picked): follow it, unless there is an unsaved preview to keep.
  const lastActiveIdRef = useRef(activeThemeId);
  useEffect(() => {
    if (lastActiveIdRef.current === activeThemeId) return;
    lastActiveIdRef.current = activeThemeId;
    if (activeTheme && !isPreviewDirty) setThemeDraft(cloneTheme(activeTheme));
  }, [activeThemeId, activeTheme, isPreviewDirty]);

  const apiStatusById = useMemo(
    () => new Map(apiProviders.map((a) => [a.id, a])),
    [apiProviders]
  );

  const loadConfig = useCallback(async () => {
    if (!isTauri) return;
    setIsLoading(true);
    setError(null);
    try {
      const cfg = await getConfig();
      setDraft(cfg);
      setSavedSnapshot(JSON.stringify(cfg));
      const nextAllowed: Record<string, string> = {};
      for (const [name, profile] of Object.entries(cfg.profiles)) {
        nextAllowed[name] = (profile.allowed_providers ?? []).join(", ");
      }
      setAllowedDrafts(nextAllowed);
    } catch (err) {
      setError(formatIpcError(err));
    } finally {
      setIsLoading(false);
    }
  }, [isTauri]);

  useEffect(() => {
    void loadConfig();
  }, [loadConfig]);

  useEffect(() => {
    if (!savedToast) return;
    const timer = window.setTimeout(() => setSavedToast(null), 4500);
    return () => window.clearTimeout(timer);
  }, [savedToast]);

  const updateThemeDraft = (
    updater: (prev: ThemeDefinition) => ThemeDefinition
  ) => {
    setThemeDraft((prev) => {
      if (!prev) return prev;
      const next = updater(prev);
      applyThemeToDocument(next);
      return next;
    });
    setIsPreviewDirty(true);
  };

  const updateThemeToken = <K extends keyof ThemeTokens>(
    key: K,
    value: ThemeTokens[K]
  ) => {
    updateThemeDraft((prev) => {
      const nextTokens: ThemeTokens = {
        ...prev.tokens,
        [key]: value,
      };
      if (key === "accent" && typeof value === "string") {
        const soft = hexToRgba(value, 0.14);
        const border = hexToRgba(value, 0.36);
        if (soft) nextTokens.accent_soft = soft;
        if (border) nextTokens.accent_border = border;
      }
      return {
        ...prev,
        tokens: nextTokens,
      };
    });
  };

  const handleWallpaperFileChange = async (
    e: ChangeEvent<HTMLInputElement>
  ) => {
    const file = e.target.files?.[0];
    // Reset input value so selecting the same file again still triggers onChange
    e.target.value = "";
    if (!file) return;
    setIsProcessingWallpaper(true);
    setError(null);
    try {
      const dataUrl = await downscaleImageToDataUrl(file);
      updateThemeToken("background_image", dataUrl);
    } catch (err) {
      setError(
        err instanceof Error ? err.message : "Could not process wallpaper image"
      );
    } finally {
      setIsProcessingWallpaper(false);
    }
  };

  const handleSelectGalleryTheme = (theme: ThemeDefinition) => {
    setError(null);
    setThemeDraft(cloneTheme(theme));
    setIsPreviewDirty(false);
    onSelectTheme(theme);
  };

  const handleDuplicateAsCustom = () => {
    if (!themeDraft) return;
    setError(null);
    const baseId = sanitizeThemeId(themeDraft.id).replace(/-custom(-\d+)?$/, "");
    let candidateId = `${baseId}-custom`;
    let suffix = 2;
    while (themes.some((t) => t.id === candidateId)) {
      candidateId = `${baseId}-custom-${suffix}`;
      suffix += 1;
    }
    const duplicated: ThemeDefinition = {
      ...cloneTheme(themeDraft),
      id: candidateId,
      name: `${themeDraft.name} Custom`,
    };
    setThemeDraft(duplicated);
    setIsPreviewDirty(true);
    applyThemeToDocument(duplicated);
    setSavedToast(
      `Duplicated "${duplicated.name}" into Live Editor. Save to write ~/.omegaz/themes/${duplicated.id}.toml.`
    );
  };

  const handleRevertPreview = () => {
    if (!activeTheme) return;
    setError(null);
    const restored = cloneTheme(activeTheme);
    setThemeDraft(restored);
    setIsPreviewDirty(false);
    applyThemeToDocument(restored);
  };

  const handleSaveTheme = async () => {
    if (!themeDraft || isSavingTheme) return;
    const invalid = invalidThemeTokens(themeDraft);
    if (invalid.length > 0) {
      setError(
        `Fix these values before saving (they are not valid CSS): ${invalid.join(", ")}`
      );
      return;
    }
    const { id: sanitizedId, name: trimmedName } = plannedThemeSave(themeDraft);
    const normalizedTheme: ThemeDefinition = {
      ...cloneTheme(themeDraft),
      id: sanitizedId,
      name: trimmedName,
      mode: themeDraft.mode === "light" ? "light" : "dark",
    };

    if (!isTauri) {
      const nextThemes = [
        ...themes.filter((t) => t.id !== sanitizedId),
        normalizedTheme,
      ].sort((a, b) => a.name.localeCompare(b.name));
      setThemeDraft(cloneTheme(normalizedTheme));
      setIsPreviewDirty(false);
      onThemesUpdated(nextThemes, normalizedTheme.id);
      setSavedToast(
        `Applied "${normalizedTheme.name}" in browser preview mode.`
      );
      return;
    }

    setIsSavingTheme(true);
    setError(null);
    setSavedToast(null);
    try {
      const refreshed = await saveTheme(normalizedTheme);
      setThemeDraft(cloneTheme(normalizedTheme));
      setIsPreviewDirty(false);
      const shouldActivateNow =
        !uiSettings.follow_system_theme ||
        (normalizedTheme.mode === "light") === !systemDark;
      onThemesUpdated(
        refreshed,
        shouldActivateNow ? normalizedTheme.id : activeThemeId
      );
      onSelectTheme(normalizedTheme);
      setSavedToast(
        `Saved theme "${normalizedTheme.name}" to ${homeDir}/themes/${sanitizedId}.toml`
      );
    } catch (err) {
      setError(formatIpcError(err));
    } finally {
      setIsSavingTheme(false);
    }
  };

  /** Puts a built-in theme back to how it shipped (deletes its file). */
  const handleResetTheme = async () => {
    if (!themeDraft || isDeletingTheme) return;
    const targetId = sanitizeThemeId(themeDraft.id);
    if (!builtinIds.includes(targetId)) return;
    const name = themes.find((t) => t.id === targetId)?.name ?? targetId;
    const ok = await confirmDialog({
      title: `Reset "${name}"?`,
      message: "It goes back to the built-in version. Your edits to it will be lost.",
      confirmLabel: "Reset",
      danger: true,
    });
    if (!ok) return;
    setIsDeletingTheme(true);
    setError(null);
    try {
      const refreshed = await resetTheme(targetId);
      onThemesUpdated(refreshed, activeThemeId);
      const restored = refreshed.find((t) => t.id === targetId);
      if (restored) {
        setThemeDraft(cloneTheme(restored));
        if (targetId === activeThemeId) applyThemeToDocument(restored);
      }
      setIsPreviewDirty(false);
      setSavedToast(`"${name}" is back to the built-in version.`);
    } catch (err) {
      setError(formatIpcError(err));
    } finally {
      setIsDeletingTheme(false);
    }
  };

  const handleDeleteTheme = async () => {
    if (!themeDraft || isDeletingTheme) return;
    const targetId = sanitizeThemeId(themeDraft.id);
    if (targetId === activeThemeId) return;

    if (!isTauri) {
      const nextThemes = themes.filter((t) => t.id !== targetId);
      onThemesUpdated(nextThemes, activeThemeId);
      if (activeTheme) {
        setThemeDraft(cloneTheme(activeTheme));
        applyThemeToDocument(activeTheme);
      }
      setIsPreviewDirty(false);
      setSavedToast(`Deleted "${themeDraft.name}" from preview list.`);
      return;
    }

    setIsDeletingTheme(true);
    setError(null);
    setSavedToast(null);
    try {
      const refreshed = await deleteTheme(targetId);
      onThemesUpdated(refreshed, activeThemeId);
      const fallbackActive =
        refreshed.find((t) => t.id === activeThemeId) ?? refreshed[0] ?? null;
      if (fallbackActive) {
        setThemeDraft(cloneTheme(fallbackActive));
        applyThemeToDocument(fallbackActive);
      }
      setIsPreviewDirty(false);
      setSavedToast(`Deleted theme "${targetId}.toml"`);
    } catch (err) {
      setError(formatIpcError(err));
    } finally {
      setIsDeletingTheme(false);
    }
  };

  const [newProfileName, setNewProfileName] = useState("");
  const newProfileError = (() => {
    const n = newProfileName.trim();
    if (!n) return null;
    if (!PROFILE_NAME_RE.test(n)) {
      return "Use lowercase letters, digits, - or _ (up to 32), starting with a letter or digit.";
    }
    if (draft?.profiles[n]) return `There is already a profile called "${n}".`;
    return null;
  })();

  const addProfile = () => {
    const name = newProfileName.trim();
    if (!draft || !name || newProfileError) return;
    const base = draft.profiles[draft.default_profile] ?? Object.values(draft.profiles)[0];
    setDraft((prev) =>
      prev
        ? {
            ...prev,
            profiles: {
              ...prev.profiles,
              [name]: {
                provider: base?.provider ?? "ollama",
                model: base?.model ?? "auto",
                api_key_env: "",
                knowledge_dir: `profiles/${name}/knowledge`,
                privacy: "standard",
                allowed_providers: [],
              },
            },
          }
        : prev
    );
    setNewProfileName("");
  };

  const deleteProfile = async (name: string) => {
    if (!draft || name === draft.default_profile || Object.keys(draft.profiles).length <= 1) return;
    const ok = await confirmDialog({
      title: `Remove profile "${name}"?`,
      message: `Its chats, knowledge and permission rules stay on disk in ${homeDir}/profiles/${name} until you delete that folder. Takes effect when you save.`,
      confirmLabel: "Remove",
      danger: true,
    });
    if (!ok) return;
    setDraft((prev) => {
      if (!prev) return prev;
      const profiles = { ...prev.profiles };
      delete profiles[name];
      return { ...prev, profiles };
    });
    setAllowedDrafts((prev) => {
      const next = { ...prev };
      delete next[name];
      return next;
    });
  };

  const updateProfile = (
    name: string,
    patch: Partial<ProfileConfigDto>
  ) => {
    setDraft((prev) => {
      if (!prev) return prev;
      const existing = prev.profiles[name];
      if (!existing) return prev;
      return {
        ...prev,
        profiles: {
          ...prev.profiles,
          [name]: {
            ...existing,
            ...patch,
          },
        },
      };
    });
  };

  const updateProvider = (
    providerId: string,
    patch: Partial<ProviderSettings>
  ) => {
    setDraft((prev) => {
      if (!prev) return prev;
      const existing = prev.providers[providerId] ?? {};
      return {
        ...prev,
        providers: {
          ...prev.providers,
          [providerId]: {
            ...existing,
            ...patch,
          },
        },
      };
    });
  };

  const handleSave = async () => {
    if (!isTauri || !draft || isSaving) return;
    setIsSaving(true);
    setError(null);
    setSavedToast(null);

    const normalizedProfiles: Record<string, ProfileConfigDto> = {};
    for (const [name, profile] of Object.entries(draft.profiles)) {
      const rawAllowed = allowedDrafts[name];
      normalizedProfiles[name] = {
        ...profile,
        provider: profile.provider.trim(),
        model: profile.model.trim(),
        allowed_providers:
          rawAllowed !== undefined
            ? parseCommaList(rawAllowed)
            : profile.allowed_providers ?? [],
      };
    }

    const normalizedProviders: Record<string, ProviderSettings> = {
      ...draft.providers,
    };
    for (const spec of PROVIDER_CARDS) {
      const current = draft.providers[spec.id];
      if (!current) continue;
      const cleaned: ProviderSettings = {};
      if (spec.fields.includes("api_key_env")) {
        cleaned.api_key_env = normalizeOptionalString(current.api_key_env);
      }
      if (spec.fields.includes("base_url")) {
        cleaned.base_url = normalizeOptionalString(current.base_url);
      }
      if (spec.fields.includes("default_model")) {
        cleaned.default_model = normalizeOptionalString(current.default_model);
      }
      if (spec.fields.includes("effort")) {
        cleaned.effort = normalizeOptionalString(current.effort);
      }
      if (spec.fields.includes("timeout_secs")) {
        cleaned.timeout_secs =
          typeof current.timeout_secs === "number" &&
          Number.isFinite(current.timeout_secs) &&
          current.timeout_secs > 0
            ? Math.floor(current.timeout_secs)
            : null;
      }
      normalizedProviders[spec.id] = cleaned;
    }

    const payload: ConfigDto = {
      default_profile: draft.default_profile,
      theme: activeThemeId || draft.theme,
      profiles: normalizedProfiles,
      providers: normalizedProviders,
    };

    try {
      const updatedInfo = await saveConfig(payload);
      setDraft(payload);
      setSavedSnapshot(JSON.stringify(payload));
      setSavedToast("Settings saved to ~/.omegaz/config.toml");
      onSaved(updatedInfo);
    } catch (err) {
      setError(formatIpcError(err));
    } finally {
      setIsSaving(false);
    }
  };

  const profileNames = draft ? sortProfileNames(Object.keys(draft.profiles)) : [];
  const isDirty = Boolean(draft) && savedSnapshot !== null && JSON.stringify(draft) !== savedSnapshot;
  const hasUnsavedChanges = isDirty || isPreviewDirty;
  // accent on the main panel color: links, highlights and focus rings sit there
  const accentContrast = themeDraft
    ? contrastRatio(themeDraft.tokens.accent, themeDraft.tokens.bg_surface)
    : null;
  useEffect(() => {
    onDirtyChange?.(hasUnsavedChanges);
  }, [hasUnsavedChanges, onDirtyChange]);
  const sanitizedDraftId = themeDraft ? sanitizeThemeId(themeDraft.id) : "";
  const canDeleteDraft =
    Boolean(themeDraft) &&
    sanitizedDraftId !== activeThemeId &&
    // a built-in theme's file is removed with "Reset to default" instead
    !builtinIds.includes(sanitizedDraftId) &&
    themes.some((t) => t.id === sanitizedDraftId);

  const sectionMeta: Record<
    SettingsSubTab,
    { title: string; subtitle: string }
  > = {
    general: {
      title: "General",
      subtitle: "Notifications, keyboard shortcuts and where omegaZ keeps its files.",
    },
    appearance: {
      title: "Appearance",
      subtitle: "Pick a theme, then tweak its accent, background and glass. Changes preview live.",
    },
    permissions: {
      title: "Permissions",
      subtitle:
        "Actions agents may take without asking: writing files, running commands.",
    },
    profiles: {
      title: "Profiles",
      subtitle:
        "Each profile has its own agent, model, knowledge and privacy. Strict profiles only talk to providers you allow.",
    },
    providers: {
      title: "Providers",
      subtitle: "Defaults for each provider. Click one to change its model, effort or timeout.",
    },
  };

  return (
    <div className="settings-layout">
      <aside className="settings-rail" aria-label="Settings Sections">
        <nav className="settings-rail-nav">
          {RAIL_ITEMS.map((item) => (
            <button
              key={item.id}
              type="button"
              className={`settings-rail-item ${subTab === item.id ? "is-active" : ""}`}
              onClick={() => setSubTab(item.id)}
              aria-current={subTab === item.id ? "page" : undefined}
            >
              <Icon name={item.icon} size={15} className="settings-rail-icon" />
              <span>{item.label}</span>
            </button>
          ))}
        </nav>

        <div className="settings-rail-footer" title={homeDir}>
          {homeDir}
        </div>
      </aside>

      <div className="settings-pane">
        <div className="settings-pane-header">
          <div className="settings-pane-heading">
            <h3 className="settings-pane-title">{sectionMeta[subTab].title}</h3>
            <p className="settings-pane-subtitle">
              {sectionMeta[subTab].subtitle}
            </p>
          </div>
        </div>

        <div className="settings-pane-scroll">

        {savedToast && (
          <div className="banner is-success settings-banner" role="status">
            <div className="banner-text">
              <span className="banner-title">{savedToast}</span>
            </div>
            <button
              type="button"
              className="btn"
              onClick={() => setSavedToast(null)}
            >
              Dismiss
            </button>
          </div>
        )}

        {error && (
          <div className="banner is-error settings-banner" role="alert">
            <div className="banner-text">
              <span className="banner-title">Configuration error</span>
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

        {subTab === "general" ? (
          <>
            <section className="ap-section" aria-label="Notifications">
              <h4 className="ap-title">Notifications</h4>
              <div className="ap-row">
                <div className="ap-row-label">
                  <span>Tell me when Cowork needs me</span>
                  <small>
                    A system notification when a task waits for your OK, is ready for review or
                    fails, only while omegaZ isn&apos;t the window in front
                  </small>
                </div>
                <button
                  type="button"
                  role="switch"
                  aria-checked={uiSettings.notifications}
                  aria-label="Cowork notifications"
                  className={`toggle-switch ${uiSettings.notifications ? "is-on" : ""}`}
                  onClick={() =>
                    onUiSettingsChange({ ...uiSettings, notifications: !uiSettings.notifications })
                  }
                >
                  <span className="toggle-switch-thumb" aria-hidden="true" />
                </button>
              </div>
            </section>

            <section className="ap-section" aria-label="Keyboard shortcuts">
              <h4 className="ap-title">Keyboard shortcuts</h4>
              <dl className="gn-shortcuts">
                {SHORTCUTS.map((sc) => (
                  <div key={`${sc.keys}-${sc.what}`} className="gn-shortcut">
                    <dt>
                      <kbd>{sc.keys}</kbd>
                    </dt>
                    <dd>{sc.what}</dd>
                  </div>
                ))}
              </dl>
            </section>

            <section className="ap-section" aria-label="About">
              <h4 className="ap-title">About</h4>
              <dl className="gn-about">
                <div>
                  <dt>Version</dt>
                  <dd>{appVersion ?? "–"}</dd>
                </div>
                <div>
                  <dt>Data folder</dt>
                  <dd>
                    <code>{homeDir}</code>
                  </dd>
                </div>
              </dl>
            </section>
          </>
        ) : subTab === "permissions" ? (
          <PermissionRules
            isTauri={isTauri}
            profiles={draft ? sortProfileNames(Object.keys(draft.profiles)) : []}
          />
        ) : subTab === "appearance" ? (
          <>
            <section className="ap-section" aria-label="Display">
              <h4 className="ap-title">Display</h4>
              <div className="ap-row">
                <div className="ap-row-label">
                  <span>Match system appearance</span>
                  <small>Use a light theme by day and a dark one when {IS_MAC ? "macOS" : "your system"} switches to dark</small>
                </div>
                <button
                  type="button"
                  role="switch"
                  aria-checked={uiSettings.follow_system_theme}
                  aria-label="Match system appearance"
                  className={`toggle-switch ${uiSettings.follow_system_theme ? "is-on" : ""}`}
                  onClick={() =>
                    onUiSettingsChange({
                      ...uiSettings,
                      follow_system_theme: !uiSettings.follow_system_theme,
                    })
                  }
                >
                  <span className="toggle-switch-thumb" aria-hidden="true" />
                </button>
              </div>
              {uiSettings.follow_system_theme && (
                <div className="ap-row">
                  <div className="ap-row-label">
                    <span>Light and dark themes</span>
                    <small>
                      Showing the {systemDark ? "dark" : "light"} one now. Picking a theme below
                      fills the matching slot.
                    </small>
                  </div>
                  <div className="ap-pair">
                    {(["light", "dark"] as const).map((mode) => {
                      const key = mode === "light" ? "light_theme" : "dark_theme";
                      return (
                        <label key={mode} className="settings-field">
                          <span className="settings-field-label">{mode === "light" ? "Light" : "Dark"}</span>
                          <select
                            className="settings-select"
                            value={uiSettings[key]}
                            onChange={(e) => onUiSettingsChange({ ...uiSettings, [key]: e.target.value })}
                          >
                            {themes
                              .filter((t) => (t.mode === "light") === (mode === "light"))
                              .map((t) => (
                                <option key={t.id} value={t.id}>
                                  {t.name}
                                </option>
                              ))}
                          </select>
                        </label>
                      );
                    })}
                  </div>
                </div>
              )}
              <div className="ap-row">
                <div className="ap-row-label">
                  <span>Content width</span>
                  <small>
                    How wide Chat and Cowork get on a big window.{" "}
                    {CONTENT_WIDTH_HINT[uiSettings.content_width]}
                  </small>
                </div>
                <Segmented
                  value={uiSettings.content_width}
                  options={[
                    { id: "comfortable", label: "Comfortable" },
                    { id: "wide", label: "Wide" },
                    { id: "full", label: "Full" },
                  ]}
                  onChange={(v) => onUiSettingsChange({ ...uiSettings, content_width: v })}
                  ariaLabel="Content width"
                />
              </div>
              <div className="ap-row">
                <div className="ap-row-label">
                  <span>Interface size</span>
                  <small>Text, controls and code, all together</small>
                </div>
                <Segmented
                  value={String(uiSettings.ui_scale)}
                  options={UI_SCALES.map((n) => ({ id: String(n), label: `${n}%` }))}
                  onChange={(v) => onUiSettingsChange({ ...uiSettings, ui_scale: Number(v) })}
                  ariaLabel="Interface size"
                />
              </div>
            </section>

            <section className="ap-section" aria-label="Theme">
              <h4 className="ap-title">
                Theme
                <button
                  type="button"
                  className="sp-link ap-new"
                  onClick={handleDuplicateAsCustom}
                  disabled={!themeDraft || isSavingTheme}
                  title="Start a custom theme from the current one"
                >
                  <Icon name="plus" size={12} />
                  New theme
                </button>
              </h4>
              <div className="ap-themes">
                {themes.map((theme) => {
                  const isActive = theme.id === activeThemeId;
                  return (
                    <button
                      key={theme.id}
                      type="button"
                      className={`theme-card ap-theme ${isActive ? "is-active" : ""}`}
                      onClick={() => handleSelectGalleryTheme(theme)}
                      aria-pressed={isActive}
                      title={theme.description || theme.name}
                    >
                      <div
                        className="theme-preview"
                        style={{
                          backgroundColor: theme.tokens.bg_app,
                          backgroundImage: formatBackgroundImageCss(
                            theme.tokens.background_image
                          ),
                          backgroundSize: "cover",
                          backgroundPosition: "center",
                          borderColor: theme.tokens.border_subtle,
                        }}
                      >
                        <div
                          className="theme-preview-sidebar"
                          style={{
                            backgroundColor: theme.tokens.bg_sidebar,
                            borderRightColor: theme.tokens.border_subtle,
                          }}
                        >
                          <span
                            className="theme-preview-dot"
                            style={{ backgroundColor: theme.tokens.accent }}
                          />
                          <span
                            className="theme-preview-bar"
                            style={{
                              backgroundColor: theme.tokens.text_secondary,
                            }}
                          />
                          <span
                            className="theme-preview-bar is-short"
                            style={{ backgroundColor: theme.tokens.text_muted }}
                          />
                        </div>
                        <div className="theme-preview-main">
                          <div
                            className="theme-preview-surface"
                            style={{
                              backgroundColor: theme.tokens.bg_surface,
                              borderColor: theme.tokens.border_default,
                            }}
                          >
                            <span
                              className="theme-preview-line"
                              style={{
                                backgroundColor: theme.tokens.text_primary,
                              }}
                            />
                            <span
                              className="theme-preview-line is-short"
                              style={{ backgroundColor: theme.tokens.accent }}
                            />
                          </div>
                        </div>
                      </div>

                      <div className="ap-theme-meta">
                        <span className="ap-theme-name">{theme.name}</span>
                        {theme.tokens.glass_mode && <span className="ap-tag">Glass</span>}
                        {uiSettings.follow_system_theme && uiSettings.light_theme === theme.id && (
                          <span className="ap-tag">Light slot</span>
                        )}
                        {uiSettings.follow_system_theme && uiSettings.dark_theme === theme.id && (
                          <span className="ap-tag">Dark slot</span>
                        )}
                        {isActive && <Icon name="check" size={13} />}
                      </div>
                    </button>
                  );
                })}
              </div>
            </section>

            {themeDraft && (
              <section className="ap-section" aria-label="Customize">
                <h4 className="ap-title">
                  Customize
                  <span>{themeDraft.name}</span>
                </h4>

                <div className="ap-row">
                  <div className="ap-row-label">
                    <span>Accent</span>
                    <small>Buttons, links and highlights</small>
                  </div>
                  <div className="ap-swatches">
                    {ACCENT_PRESETS.map((preset) => {
                      const hex = themeDraft.mode === "light" ? preset.light : preset.dark;
                      return (
                        <button
                          key={preset.name}
                          type="button"
                          className={`ap-swatch ${
                            themeDraft.tokens.accent.toLowerCase() === hex ? "is-active" : ""
                          }`}
                          style={{ backgroundColor: hex }}
                          onClick={() => updateThemeToken("accent", hex)}
                          aria-label={`Accent ${preset.name}`}
                          aria-pressed={themeDraft.tokens.accent.toLowerCase() === hex}
                          title={`${preset.name} ${hex}`}
                        />
                      );
                    })}
                    <label className="ap-swatch is-custom" title="Custom color">
                      <input
                        type="color"
                        value={normalizeHexForColorInput(themeDraft.tokens.accent)}
                        onChange={(e) => updateThemeToken("accent", e.target.value)}
                        aria-label="Custom accent color"
                      />
                      <Icon name="plus" size={12} />
                    </label>
                  </div>
                </div>
                {accentContrast !== null && (
                  <p
                    className={`ap-contrast ${accentContrast < 4.5 ? "is-warn" : ""}`}
                    role={accentContrast < 4.5 ? "status" : undefined}
                  >
                    Accent contrast {accentContrast.toFixed(1)}:1 on panels
                    {accentContrast < 4.5
                      ? accentContrast < 3
                        ? ". Too low: links and highlights will be hard to see. Aim for 4.5:1."
                        : ". Below 4.5:1: fine for buttons and icons, hard to read as text."
                      : ". Easy to read."}
                  </p>
                )}

                <div className="ap-row">
                  <div className="ap-row-label">
                    <span>Background</span>
                    <small>A gradient or your own image behind the app</small>
                  </div>
                  <div className="ap-bg">
                    <div className="ap-swatches">
                      {WALLPAPER_PRESETS.map((preset) => {
                        const currentBg = themeDraft.tokens.background_image?.trim() || null;
                        const isSelected = currentBg === preset.value;
                        return (
                          <button
                            key={preset.id}
                            type="button"
                            className={`ap-bg-swatch ${isSelected ? "is-active" : ""}`}
                            onClick={() => updateThemeToken("background_image", preset.value)}
                            title={preset.label}
                            aria-label={`Background ${preset.label}`}
                            style={{
                              backgroundColor: themeDraft.tokens.bg_app,
                              backgroundImage: formatBackgroundImageCss(preset.value),
                            }}
                          >
                            {preset.value === null && <Icon name="x" size={12} />}
                          </button>
                        );
                      })}
                      {themeDraft.tokens.background_image &&
                        !WALLPAPER_PRESETS.some(
                          (p) => p.value === themeDraft.tokens.background_image?.trim()
                        ) && (
                          <span
                            className="ap-bg-swatch is-active"
                            title="Your image"
                            style={{
                              backgroundColor: themeDraft.tokens.bg_app,
                              backgroundImage: formatBackgroundImageCss(
                                themeDraft.tokens.background_image
                              ),
                            }}
                          />
                        )}
                    </div>
                    <input
                      ref={wallpaperInputRef}
                      type="file"
                      accept="image/*"
                      className="sr-only"
                      onChange={(e) => void handleWallpaperFileChange(e)}
                    />
                    <button
                      type="button"
                      className="cw-ghost-btn"
                      onClick={() => wallpaperInputRef.current?.click()}
                      disabled={isProcessingWallpaper}
                      title="Images are resized to 1920px so theme files stay small"
                    >
                      <Icon name="upload" size={13} />
                      {isProcessingWallpaper ? "Optimizing…" : "Image…"}
                    </button>
                  </div>
                </div>

                <div className="ap-row">
                  <div className="ap-row-label">
                    <span>Glass</span>
                    <small>Frosted, see-through panels over the background</small>
                  </div>
                  <button
                    type="button"
                    role="switch"
                    aria-checked={Boolean(themeDraft.tokens.glass_mode)}
                    aria-label="Glass"
                    className={`toggle-switch ${themeDraft.tokens.glass_mode ? "is-on" : ""}`}
                    onClick={() =>
                      updateThemeDraft((prev) => {
                        const turningOn = !prev.tokens.glass_mode;
                        const hasBackdrop = Boolean(prev.tokens.background_image?.trim());
                        return {
                          ...prev,
                          tokens: {
                            ...prev.tokens,
                            glass_mode: turningOn,
                            // glass needs something behind it to show through
                            background_image:
                              turningOn && !hasBackdrop
                                ? WALLPAPER_PRESETS[0].value
                                : prev.tokens.background_image,
                          },
                        };
                      })
                    }
                  >
                    <span className="toggle-switch-thumb" aria-hidden="true" />
                  </button>
                </div>
                {themeDraft.tokens.glass_mode && glassOverriddenByOs && (
                  <p className="ap-contrast is-warn" role="status">
                    Glass is off right now because {IS_MAC ? "macOS" : "your system"} asks for reduced
                    transparency or more contrast. Panels stay solid until that setting changes.
                  </p>
                )}
                {themeDraft.tokens.glass_mode && (
                  <div className="ap-glass">
                  <div className="glass-sliders-grid">
                    <label className="glass-slider-field">
                      <div className="glass-slider-header">
                        <span className="settings-field-label">Glass blur</span>
                        <span className="glass-slider-value">
                          {themeDraft.tokens.glass_blur ?? 16}px
                        </span>
                      </div>
                      <input
                        type="range"
                        className="settings-range"
                        min={4}
                        max={32}
                        step={1}
                        value={themeDraft.tokens.glass_blur ?? 16}
                        onChange={(e) =>
                          updateThemeToken("glass_blur", Number(e.target.value))
                        }
                      />
                    </label>

                    <label className="glass-slider-field">
                      <div className="glass-slider-header">
                        <span className="settings-field-label">
                          Surface opacity
                        </span>
                        <span className="glass-slider-value">
                          {themeDraft.tokens.surface_opacity ?? 78}%
                        </span>
                      </div>
                      <input
                        type="range"
                        className="settings-range"
                        min={45}
                        max={95}
                        step={1}
                        value={themeDraft.tokens.surface_opacity ?? 78}
                        onChange={(e) =>
                          updateThemeToken(
                            "surface_opacity",
                            Number(e.target.value)
                          )
                        }
                      />
                    </label>

                    <label className="glass-slider-field">
                      <div className="glass-slider-header">
                        <span className="settings-field-label">
                          Background dimming
                        </span>
                        <span className="glass-slider-value">
                          {themeDraft.tokens.bg_overlay_opacity ?? 55}%
                        </span>
                      </div>
                      <input
                        type="range"
                        className="settings-range"
                        min={10}
                        max={90}
                        step={1}
                        value={themeDraft.tokens.bg_overlay_opacity ?? 55}
                        onChange={(e) =>
                          updateThemeToken(
                            "bg_overlay_opacity",
                            Number(e.target.value)
                          )
                        }
                      />
                    </label>
                  </div>
                  {(themeDraft.tokens.surface_opacity ?? 78) < LOW_SURFACE_OPACITY && (
                    <p className="ap-contrast is-warn" role="status">
                      Below {LOW_SURFACE_OPACITY}% surface opacity, text over a busy background gets
                      hard to read.
                    </p>
                  )}
                  <p className="ap-contrast">
                    Background dimming darkens or lightens the image behind the panels.
                  </p>

                  </div>
                )}

                <details className="ap-advanced">
                  <summary>
                    <Icon name="chevron-right" size={12} />
                    Advanced: every color, fonts, corners, theme file
                  </summary>
                  <div className="ap-advanced-body">
                    <span className="ap-sub">Colors</span>
                  <div className="theme-color-grid">
                    {COLOR_TOKEN_FIELDS.map(({ key, label }) => {
                      const rawValue = themeDraft.tokens[key];
                      const pickerHex = normalizeHexForColorInput(rawValue);
                      return (
                        <div key={key} className="theme-color-field">
                          <span className="theme-color-label">{label}</span>
                          <div className="theme-color-controls">
                            <input
                              type="color"
                              className="theme-swatch-input"
                              aria-label={`${label} color picker`}
                              value={pickerHex}
                              onChange={(e) =>
                                updateThemeToken(key, e.target.value)
                              }
                            />
                            <input
                              type="text"
                              className={`workbench-input settings-mono-input theme-hex-input ${
                                isValidCssColor(rawValue) ? "" : "is-invalid"
                              }`}
                              aria-label={`${label} hex value`}
                              aria-invalid={!isValidCssColor(rawValue)}
                              value={rawValue}
                              onChange={(e) =>
                                updateThemeToken(key, e.target.value)
                              }
                              aria-describedby={
                                isValidCssColor(rawValue) ? undefined : `theme-color-error-${key}`
                              }
                            />
                          </div>
                          {!isValidCssColor(rawValue) && (
                            <span className="theme-color-error" id={`theme-color-error-${key}`}>
                              Not a color yet: the preview keeps the last valid one.
                            </span>
                          )}
                        </div>
                      );
                    })}
                  </div>
                    <span className="ap-sub">Corners &amp; fonts</span>
                  <div className="settings-grid">
                    <label className="settings-field">
                      <span className="settings-field-label">Radius Small</span>
                      <input
                        type="text"
                        className="workbench-input settings-mono-input"
                        value={themeDraft.tokens.radius_sm}
                        onChange={(e) =>
                          updateThemeToken("radius_sm", e.target.value)
                        }
                        placeholder="5px"
                      />
                    </label>

                    <label className="settings-field">
                      <span className="settings-field-label">
                        Radius Medium
                      </span>
                      <input
                        type="text"
                        className="workbench-input settings-mono-input"
                        value={themeDraft.tokens.radius_md}
                        onChange={(e) =>
                          updateThemeToken("radius_md", e.target.value)
                        }
                        placeholder="8px"
                      />
                    </label>

                    <label className="settings-field settings-field-wide">
                      <span className="settings-field-label">Sans Font</span>
                      <input
                        type="text"
                        className="workbench-input settings-mono-input"
                        value={themeDraft.tokens.font_sans}
                        onChange={(e) =>
                          updateThemeToken("font_sans", e.target.value)
                        }
                      />
                    </label>

                    <label className="settings-field settings-field-wide">
                      <span className="settings-field-label">Mono Font</span>
                      <input
                        type="text"
                        className="workbench-input settings-mono-input"
                        value={themeDraft.tokens.font_mono}
                        onChange={(e) =>
                          updateThemeToken("font_mono", e.target.value)
                        }
                      />
                    </label>
                  </div>
                    <span className="ap-sub">Theme file</span>
                <div className="settings-grid">
                  <label className="settings-field">
                    <span className="settings-field-label">Name</span>
                    <input
                      type="text"
                      className="workbench-input"
                      value={themeDraft.name}
                      onChange={(e) =>
                        updateThemeDraft((prev) => ({
                          ...prev,
                          name: e.target.value,
                        }))
                      }
                      placeholder="My Custom Theme"
                    />
                  </label>

                  <label className="settings-field">
                    <span className="settings-field-label">Mode</span>
                    <select
                      className="settings-select"
                      value={themeDraft.mode === "light" ? "light" : "dark"}
                      onChange={(e) =>
                        updateThemeDraft((prev) => ({
                          ...prev,
                          mode: e.target.value as "dark" | "light",
                        }))
                      }
                    >
                      <option value="dark">Dark</option>
                      <option value="light">Light</option>
                    </select>
                  </label>

                  <label className="settings-field settings-field-wide">
                    <span className="settings-field-label">Description</span>
                    <input
                      type="text"
                      className="workbench-input"
                      value={themeDraft.description}
                      onChange={(e) =>
                        updateThemeDraft((prev) => ({
                          ...prev,
                          description: e.target.value,
                        }))
                      }
                      placeholder="Short note describing this theme"
                    />
                  </label>
                </div>

                    <div className="ap-file-actions">
                      <span className="ap-file-path">
                        Saves to {homeDir}/themes/{plannedThemeSave(themeDraft).id}.toml
                      </span>
                      {builtinIds.includes(sanitizedDraftId) && (
                        <button
                          type="button"
                          className="sp-link"
                          onClick={() => void handleResetTheme()}
                          disabled={isSavingTheme || isDeletingTheme}
                          title="Delete your edits to this built-in theme and use the shipped version"
                        >
                          <Icon name="refresh" size={12} />
                          Reset to default
                        </button>
                      )}
                      <button
                        type="button"
                        className="sp-link ap-delete"
                        onClick={() => void handleDeleteTheme()}
                        disabled={!canDeleteDraft || isSavingTheme || isDeletingTheme}
                        title={
                          sanitizedDraftId === activeThemeId
                            ? "Switch to another theme before deleting the active theme"
                            : "Delete this theme file"
                        }
                      >
                        <Icon name="trash" size={12} />
                        {isDeletingTheme ? "Deleting…" : "Delete theme"}
                      </button>
                    </div>
                  </div>
                </details>
              </section>
            )}

            {isPreviewDirty && themeDraft && (
              <div className="sp-savebar" role="region" aria-label="Unsaved theme changes">
                <span>
                  {plannedThemeSave(themeDraft).isCopyOfBuiltin
                    ? `Previewing changes. Saving creates "${plannedThemeSave(themeDraft).name}"; the built-in theme stays as shipped.`
                    : `Previewing changes to ${themeDraft.name}`}
                </span>
                <button
                  type="button"
                  className="btn"
                  onClick={handleRevertPreview}
                  disabled={isSavingTheme || isDeletingTheme}
                >
                  Revert
                </button>
                <button
                  type="button"
                  className="btn btn-primary"
                  onClick={() => void handleSaveTheme()}
                  disabled={isSavingTheme || isDeletingTheme}
                >
                  {isSavingTheme ? "Saving…" : "Save theme"}
                </button>
              </div>
            )}
          </>
        ) : !isTauri ? (
          <div className="card">
            <h3 className="card-title">
              {subTab === "profiles" ? "Profiles" : "Provider Settings"}
            </h3>
            <p className="card-desc">
              Launch via the omegaZ desktop app (<code>cargo tauri dev</code>)
              to edit profiles and provider configuration in{" "}
              <code>~/.omegaz/config.toml</code>.
            </p>
          </div>
        ) : isLoading && !draft ? (
          <div className="card">
            <p className="card-desc">Loading configuration…</p>
          </div>
        ) : draft ? (
          <>
            {subTab === "profiles" && (
              <div className="sp-list">
                {profileNames.map((name) => {
                  const profile = draft.profiles[name];
                  const isStrict = profile.privacy === "strict";
                  const isDefault = draft.default_profile === name;
                  const allowed = profile.allowed_providers ?? [];
                  const options: ProviderOption[] = PROVIDER_CARDS.some(
                    (c) => c.id === profile.provider
                  )
                    ? PROVIDER_CARDS
                    : [
                        { id: profile.provider, label: profile.provider, kind: "cli" },
                        ...PROVIDER_CARDS,
                      ];
                  return (
                    <section key={name} className="sp-profile" aria-label={`Profile ${name}`}>
                      <header className="sp-profile-head">
                        <span className="sp-profile-name">{name}</span>
                        {isDefault ? (
                          <span className="sp-badge">Default</span>
                        ) : (
                          <button
                            type="button"
                            className="sp-link"
                            onClick={() =>
                              setDraft((prev) =>
                                prev ? { ...prev, default_profile: name } : prev
                              )
                            }
                            disabled={isSaving}
                          >
                            Set as default
                          </button>
                        )}
                        <span className="sp-profile-path" title={profile.knowledge_dir}>
                          <Icon name="book" size={11} />
                          {profile.knowledge_dir}
                        </span>
                        {!isDefault && profileNames.length > 1 && (
                          <button
                            type="button"
                            className="sp-link sp-profile-remove"
                            onClick={() => deleteProfile(name)}
                            disabled={isSaving}
                            aria-label={`Remove profile ${name}`}
                            title="Remove this profile (its files stay on disk)"
                          >
                            <Icon name="trash" size={12} />
                            Remove
                          </button>
                        )}
                      </header>

                      <div className="sp-fields">
                        <div className="sp-field">
                          <span className="sp-label">Agent</span>
                          <ProviderSelect
                            value={profile.provider}
                            options={options}
                            onChange={(provider) => updateProfile(name, { provider })}
                            disabled={isSaving}
                            ariaLabel={`${name} agent`}
                          />
                        </div>
                        <div className="sp-field">
                          <span className="sp-label">
                            Model
                            {loadingModelsByProvider[profile.provider] && (
                              <span className="settings-field-loading">Loading…</span>
                            )}
                          </span>
                          <div className="settings-model-picker-wrap">
                            <ModelPicker
                              models={modelsByProvider[profile.provider] ?? ["auto"]}
                              value={profile.model || "auto"}
                              disabled={isSaving}
                              onChange={(model) => updateProfile(name, { model })}
                            />
                          </div>
                        </div>
                        <div className="sp-field">
                          <span className="sp-label">Privacy</span>
                          <Segmented
                            value={profile.privacy}
                            options={[
                              { id: "standard", label: "Standard" },
                              { id: "strict", label: "Strict" },
                            ]}
                            onChange={(privacy) => updateProfile(name, { privacy })}
                            disabled={isSaving}
                            ariaLabel={`${name} privacy`}
                          />
                        </div>
                      </div>
                      <p className="sp-privacy-note">
                        {isStrict
                          ? "Strict: only the providers below can be used with this profile; any other is blocked before anything is sent."
                          : "Standard: any provider can be used."}{" "}
                        In both modes, API keys, tokens and passwords you type (chat messages,
                        Cowork goals, rules, guidance and plan steps) are replaced with a
                        placeholder before they are sent. Files an agent opens by itself are not
                        filtered.
                      </p>

                      {isStrict && (
                        <div className="sp-strict">
                          <span className="sp-label">
                            Only these providers may see this profile&apos;s data
                            {allowed.length === 0 && (
                              <span className="sp-warn">
                                None chosen, so the default list applies:{" "}
                                {DEFAULT_STRICT_PROVIDERS.map(
                                  (id) => PROVIDER_CARDS.find((c) => c.id === id)?.label ?? id
                                ).join(", ")}
                              </span>
                            )}
                          </span>
                          <ProviderChips
                            options={PROVIDER_CARDS}
                            selected={allowed}
                            disabled={isSaving}
                            onToggle={(id) => {
                              const next = allowed.includes(id)
                                ? allowed.filter((x) => x !== id)
                                : [...allowed, id];
                              setAllowedDrafts((prev) => ({ ...prev, [name]: next.join(", ") }));
                              updateProfile(name, { allowed_providers: next });
                            }}
                          />
                        </div>
                      )}
                    </section>
                  );
                })}
                <form
                  className="sp-add-profile"
                  onSubmit={(e) => {
                    e.preventDefault();
                    addProfile();
                  }}
                >
                  <label className="settings-field">
                    <span className="settings-field-label">New profile</span>
                    <input
                      type="text"
                      className="workbench-input"
                      value={newProfileName}
                      onChange={(e) => setNewProfileName(e.target.value.toLowerCase())}
                      placeholder="e.g. side-project"
                      aria-invalid={Boolean(newProfileError)}
                      aria-describedby={newProfileError ? "new-profile-error" : "new-profile-hint"}
                      disabled={isSaving}
                    />
                  </label>
                  <button
                    type="submit"
                    className="btn"
                    disabled={isSaving || !newProfileName.trim() || Boolean(newProfileError)}
                  >
                    <Icon name="plus" size={12} /> Add profile
                  </button>
                  {newProfileError ? (
                    <span className="theme-color-error" id="new-profile-error">
                      {newProfileError}
                    </span>
                  ) : (
                    <span className="sp-privacy-note" id="new-profile-hint">
                      Starts with the default profile&apos;s agent and model. Renaming isn&apos;t
                      supported yet: chats, knowledge and Cowork tasks are stored under the name.
                    </span>
                  )}
                </form>
              </div>
            )}

            {subTab === "providers" && (
              <div className="sp-groups">
                {(["cli", "local", "api"] as const).map((kind) => (
                  <section key={kind} className="sp-group" aria-label={kind}>
                    <h4 className="sp-group-title">
                      {kind === "cli" ? "CLI agents" : kind === "local" ? "Local models" : "API providers"}
                      <span>
                        {kind === "cli"
                          ? "Signed in through their own CLI"
                          : kind === "local"
                            ? "Run on this machine"
                            : "Pay per token, key read from an environment variable"}
                      </span>
                    </h4>
                    <div className="sp-rows">
                      {PROVIDER_CARDS.filter((c) => c.kind === kind).map((spec) => {
                        const current = draft.providers[spec.id] ?? {};
                        const apiStatus = apiStatusById.get(spec.id);
                        const envVarValue =
                          current.api_key_env ??
                          apiStatus?.api_key_env ??
                          spec.defaultApiKeyEnv ??
                          "";
                        const summary = [
                          current.default_model || "auto",
                          current.effort ? `effort ${current.effort}` : null,
                          current.timeout_secs ? `${current.timeout_secs}s` : null,
                        ]
                          .filter(Boolean)
                          .join(" · ");
                        return (
                          <details key={spec.id} className="sp-row">
                            <summary>
                              <ProviderIcon providerId={spec.id} size={15} />
                              <span className="sp-row-name">{spec.label}</span>
                              <span className="sp-row-summary">{summary}</span>
                              {spec.kind === "api" && apiStatus && (
                                <span
                                  className={`sp-key ${apiStatus.configured ? "is-ok" : "is-missing"}`}
                                  title={`${apiStatus.api_key_env} ${apiStatus.configured ? "is set" : "is not set"} in the environment`}
                                >
                                  {apiStatus.configured ? "Key set" : "No key"}
                                </span>
                              )}
                              <Icon name="chevron-down" size={13} />
                            </summary>
                        <div className="settings-provider-fields">
                          {spec.fields.includes("api_key_env") && (
                            <label className="settings-field">
                              <span className="settings-field-label">
                                API Key Env Var
                              </span>
                              <input
                                type="text"
                                className="workbench-input settings-mono-input"
                                value={envVarValue}
                                onChange={(e) =>
                                  updateProvider(spec.id, {
                                    api_key_env: e.target.value,
                                  })
                                }
                                placeholder={spec.defaultApiKeyEnv}
                                disabled={isSaving}
                              />
                            </label>
                          )}

                          {spec.fields.includes("base_url") && (
                            <label className="settings-field">
                              <span className="settings-field-label">
                                {spec.baseUrlLabel ?? "Base URL"}
                              </span>
                              <input
                                type="text"
                                className="workbench-input settings-mono-input"
                                value={current.base_url ?? ""}
                                onChange={(e) =>
                                  updateProvider(spec.id, {
                                    base_url: e.target.value,
                                  })
                                }
                                placeholder={spec.baseUrlPlaceholder ?? ""}
                                disabled={isSaving}
                              />
                            </label>
                          )}

                          {spec.fields.includes("default_model") && (
                            <div className="settings-field">
                              <span className="settings-field-label">
                                Default Model
                                {loadingModelsByProvider[spec.id] && (
                                  <span className="settings-field-loading">
                                    Loading…
                                  </span>
                                )}
                              </span>
                              <div className="settings-model-picker-wrap">
                                <ModelPicker
                                  models={
                                    modelsByProvider[spec.id] ?? ["auto"]
                                  }
                                  value={current.default_model || "auto"}
                                  disabled={isSaving}
                                  onChange={(model) =>
                                    updateProvider(spec.id, {
                                      default_model:
                                        model === "auto" ? null : model,
                                    })
                                  }
                                />
                              </div>
                            </div>
                          )}

                          {spec.fields.includes("effort") && (
                            <div className="settings-field settings-field-wide">
                              <span className="settings-field-label">Thinking effort</span>
                              <Segmented
                                value={current.effort ?? ""}
                                options={[
                                  { id: "", label: "Default" },
                                  ...EFFORT_LEVELS.map((level) => ({
                                    id: level,
                                    label: level === "xhigh" ? "X-High" : level[0].toUpperCase() + level.slice(1),
                                  })),
                                ]}
                                onChange={(effort) =>
                                  updateProvider(spec.id, { effort: effort || null })
                                }
                                disabled={isSaving}
                                ariaLabel={`${spec.label} thinking effort`}
                              />
                            </div>
                          )}

                          {spec.fields.includes("timeout_secs") && (
                            <label className="settings-field">
                              <span className="settings-field-label">
                                Timeout (seconds)
                              </span>
                              <input
                                type="number"
                                min={1}
                                step={1}
                                className="workbench-input settings-mono-input"
                                value={current.timeout_secs ?? ""}
                                onChange={(e) => {
                                  const raw = e.target.value.trim();
                                  updateProvider(spec.id, {
                                    timeout_secs:
                                      raw === "" ? null : Number(raw),
                                  });
                                }}
                                placeholder="120"
                                disabled={isSaving}
                              />
                            </label>
                          )}
                        </div>
                          </details>
                        );
                      })}
                    </div>
                  </section>
                ))}
              </div>
            )}

            {isDirty && (
              <div className="sp-savebar" role="region" aria-label="Unsaved changes">
                <span>Unsaved changes</span>
                <button
                  type="button"
                  className="btn"
                  onClick={() => void loadConfig()}
                  disabled={isSaving || isLoading}
                >
                  Discard
                </button>
                <button
                  type="button"
                  className="btn btn-primary"
                  onClick={() => void handleSave()}
                  disabled={isSaving}
                >
                  {isSaving ? "Saving…" : "Save changes"}
                </button>
              </div>
            )}
          </>
        ) : null}
        </div>
      </div>
    </div>
  );
}
