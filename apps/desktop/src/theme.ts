import type { ThemeDefinition, UiSettings } from "./types";

export const DEFAULT_THEME_ID = "obsidian-dark";

export const FALLBACK_THEMES: ThemeDefinition[] = [
  {
    id: "obsidian-dark",
    name: "Obsidian Dark",
    mode: "dark",
    description: "Calm neutral charcoal with cool slate accents.",
    tokens: {
      bg_app: "#0e0f11",
      bg_sidebar: "#121417",
      bg_surface: "#171a1e",
      bg_input: "#14171b",
      bg_hover: "#1e2228",
      text_primary: "#eceef1",
      text_secondary: "#9aa2b0",
      text_muted: "#828995",
      border_subtle: "#22262d",
      border_default: "#2b3038",
      accent: "#8fa8c8",
      accent_soft: "rgba(143, 168, 200, 0.12)",
      accent_border: "rgba(143, 168, 200, 0.34)",
      radius_sm: "5px",
      radius_md: "8px",
      font_sans:
        '-apple-system, BlinkMacSystemFont, "Inter", "Segoe UI", Roboto, Helvetica, Arial, sans-serif',
      font_mono:
        'ui-monospace, SFMono-Regular, "SF Mono", Menlo, Consolas, "Liberation Mono", monospace',
      background_image: null,
      glass_mode: false,
      glass_blur: 16,
      surface_opacity: 78,
      bg_overlay_opacity: 55,
    },
  },
  {
    id: "paper-light",
    name: "Paper Light",
    mode: "light",
    description: "Crisp warm editorial off-white with high-contrast ink.",
    tokens: {
      bg_app: "#f7f6f2",
      bg_sidebar: "#efede7",
      bg_surface: "#ffffff",
      bg_input: "#faf9f6",
      bg_hover: "#e7e4dc",
      text_primary: "#1c1b18",
      text_secondary: "#524f47",
      text_muted: "#6a665b",
      border_subtle: "#e3dfd5",
      border_default: "#cfc9bc",
      accent: "#2f5d8a",
      accent_soft: "rgba(47, 93, 138, 0.12)",
      accent_border: "rgba(47, 93, 138, 0.34)",
      radius_sm: "5px",
      radius_md: "8px",
      font_sans:
        '-apple-system, BlinkMacSystemFont, "Inter", "Segoe UI", Roboto, Helvetica, Arial, sans-serif',
      font_mono:
        'ui-monospace, SFMono-Regular, "SF Mono", Menlo, Consolas, "Liberation Mono", monospace',
      background_image: null,
      glass_mode: false,
      glass_blur: 16,
      surface_opacity: 78,
      bg_overlay_opacity: 55,
    },
  },
  {
    id: "frosted-aurora",
    name: "Frosted Aurora",
    mode: "dark",
    description: "Translucent frosted glass over a subtle aurora gradient.",
    tokens: {
      bg_app: "#0b0f1a",
      bg_sidebar: "#101626",
      bg_surface: "#151d30",
      bg_input: "#111829",
      bg_hover: "#1c2640",
      text_primary: "#eef2ff",
      text_secondary: "#a5b4cf",
      text_muted: "#808fab",
      border_subtle: "#222d47",
      border_default: "#2e3c5e",
      accent: "#818cf8",
      accent_soft: "rgba(129, 140, 248, 0.16)",
      accent_border: "rgba(129, 140, 248, 0.40)",
      radius_sm: "6px",
      radius_md: "10px",
      font_sans:
        '-apple-system, BlinkMacSystemFont, "Inter", "Segoe UI", Roboto, Helvetica, Arial, sans-serif',
      font_mono:
        'ui-monospace, SFMono-Regular, "SF Mono", Menlo, Consolas, "Liberation Mono", monospace',
      background_image:
        "radial-gradient(circle at 18% 20%, rgba(99, 102, 241, 0.34), transparent 48%), radial-gradient(circle at 82% 78%, rgba(45, 212, 191, 0.24), transparent 50%), linear-gradient(135deg, #0b0f1a 0%, #111827 55%, #0c1424 100%)",
      glass_mode: true,
      glass_blur: 18,
      surface_opacity: 72,
      bg_overlay_opacity: 40,
    },
  },
];

export function sanitizeThemeId(raw: string): string {
  const cleaned = raw
    .trim()
    .toLowerCase()
    .replace(/[^a-z0-9-]+/g, "-")
    .replace(/-+/g, "-")
    .replace(/^-+|-+$/g, "");
  return cleaned.length > 0 ? cleaned : "custom-theme";
}

export function normalizeHexForColorInput(
  value: string,
  fallback = "#8fa8c8"
): string {
  const trimmed = value.trim();
  if (/^#[0-9a-fA-F]{6}$/.test(trimmed)) {
    return trimmed.toLowerCase();
  }
  const shortMatch = /^#([0-9a-fA-F]{3})$/.exec(trimmed);
  if (shortMatch) {
    const [r, g, b] = shortMatch[1].split("");
    return `#${r}${r}${g}${g}${b}${b}`.toLowerCase();
  }
  return fallback;
}

export function hexToRgba(hex: string, alpha: number): string | null {
  const normalized = normalizeHexForColorInput(hex, "");
  if (!/^#[0-9a-fA-F]{6}$/.test(normalized)) {
    return null;
  }
  const r = Number.parseInt(normalized.slice(1, 3), 16);
  const g = Number.parseInt(normalized.slice(3, 5), 16);
  const b = Number.parseInt(normalized.slice(5, 7), 16);
  return `rgba(${r}, ${g}, ${b}, ${alpha})`;
}

export function formatBackgroundImageCss(bg?: string | null): string {
  const trimmed = bg?.trim() ?? "";
  if (!trimmed) return "none";
  if (/^(linear-gradient|radial-gradient|conic-gradient)\s*\(/i.test(trimmed)) {
    return trimmed;
  }
  const escaped = trimmed.replace(/"/g, '\\"');
  return `url("${escaped}")`;
}

/** True when the value is a color the browser can render (hex, rgb(), hsl(), named…). */
export function isValidCssColor(value: string | null | undefined): boolean {
  const v = value?.trim() ?? "";
  if (!v) return false;
  if (typeof CSS === "undefined" || typeof CSS.supports !== "function") return true;
  return CSS.supports("color", v);
}

function isValidCssLength(value: string | null | undefined): boolean {
  const v = value?.trim() ?? "";
  if (!v) return false;
  if (typeof CSS === "undefined" || typeof CSS.supports !== "function") return true;
  return CSS.supports("border-radius", v);
}

/** Theme color tokens that must hold a valid CSS color. */
export const THEME_COLOR_KEYS = [
  "bg_app",
  "bg_sidebar",
  "bg_surface",
  "bg_input",
  "bg_hover",
  "text_primary",
  "text_secondary",
  "text_muted",
  "border_subtle",
  "border_default",
  "accent",
  "accent_soft",
  "accent_border",
] as const;

/** Token keys whose current value would break rendering (used to block saving). */
export function invalidThemeTokens(theme: ThemeDefinition): string[] {
  const bad: string[] = THEME_COLOR_KEYS.filter((k) => !isValidCssColor(theme.tokens[k]));
  if (!isValidCssLength(theme.tokens.radius_sm)) bad.push("radius_sm");
  if (!isValidCssLength(theme.tokens.radius_md)) bad.push("radius_md");
  return bad;
}

/**
 * Translucent version of any CSS color for glass surfaces. Uses color-mix so it works for
 * hex, rgb()/rgba(), hsl() and named colors alike (hexToRgba only understood #rrggbb).
 */
function translucent(color: string, alpha: number): string {
  const pct = Math.round(Math.min(1, Math.max(0, alpha)) * 100);
  return `color-mix(in srgb, ${color} ${pct}%, transparent)`;
}

export function applyThemeToDocument(theme: ThemeDefinition): void {
  if (typeof document === "undefined") return;
  const root = document.documentElement;
  const { tokens } = theme;
  const normalizedMode = theme.mode === "light" ? "light" : "dark";

  // While someone is typing a value in the theme editor (e.g. "#1f"), it is not a valid
  // color yet. Setting it would blank every background, so keep the last valid value.
  const setColor = (names: string[], value: string) => {
    if (!isValidCssColor(value)) return;
    for (const name of names) root.style.setProperty(name, value);
  };
  const setLength = (name: string, value: string) => {
    if (isValidCssLength(value)) root.style.setProperty(name, value);
  };

  setColor(["--bg-app", "--bg-canvas"], tokens.bg_app);
  setColor(["--bg-code", "--bg-input"], tokens.bg_input);
  setColor(["--bg-sidebar"], tokens.bg_sidebar);
  setColor(["--bg-surface"], tokens.bg_surface);
  setColor(["--bg-hover", "--bg-surface-hover", "--bg-surface-active"], tokens.bg_hover);

  setColor(["--text-primary"], tokens.text_primary);
  setColor(["--text-secondary"], tokens.text_secondary);
  setColor(["--text-muted"], tokens.text_muted);

  setColor(["--border-subtle"], tokens.border_subtle);
  setColor(["--border-default", "--border-strong"], tokens.border_default);

  setColor(["--accent"], tokens.accent);
  setColor(["--accent-soft"], tokens.accent_soft);
  setColor(["--accent-border"], tokens.accent_border);

  setLength("--radius-sm", tokens.radius_sm);
  setLength("--radius-md", tokens.radius_md);
  if (tokens.font_sans?.trim()) root.style.setProperty("--font-sans", tokens.font_sans);
  if (tokens.font_mono?.trim()) root.style.setProperty("--font-mono", tokens.font_mono);

  // Background image + Glass / Translucent mode variables
  const bgRaw = tokens.background_image?.trim() ?? "";
  const isGlass = Boolean(tokens.glass_mode);
  const glassBlur = tokens.glass_blur ?? 16;
  const surfaceOpacityPct = tokens.surface_opacity ?? 78;
  const bgOverlayOpacityPct = tokens.bg_overlay_opacity ?? 55;

  root.style.setProperty("--bg-image", formatBackgroundImageCss(bgRaw));
  root.style.setProperty("--glass-blur", `${glassBlur}px`);
  root.style.setProperty("--bg-overlay-opacity", (bgOverlayOpacityPct / 100).toFixed(2));

  // glass layers reference the (already validated) base variables, so a half-typed
  // token can never make them invalid either
  if (isGlass) {
    const base = Math.min(1, Math.max(0.1, surfaceOpacityPct / 100));
    root.style.setProperty("--glass-sidebar", translucent("var(--bg-sidebar)", Math.max(0.1, base - 0.06)));
    root.style.setProperty("--glass-surface", translucent("var(--bg-surface)", base));
    root.style.setProperty("--glass-input", translucent("var(--bg-input)", Math.min(1, base + 0.04)));
    root.style.setProperty("--glass-app", translucent("var(--bg-app)", Math.max(0.1, base - 0.14)));
  } else {
    root.style.setProperty("--glass-sidebar", "var(--bg-sidebar)");
    root.style.setProperty("--glass-surface", "var(--bg-surface)");
    root.style.setProperty("--glass-input", "var(--bg-input)");
    root.style.setProperty("--glass-app", "var(--bg-app)");
  }

  root.dataset.themeMode = normalizedMode;
  root.dataset.glassMode = isGlass ? "true" : "false";
  root.dataset.hasBgImage = bgRaw.length > 0 ? "true" : "false";
  root.style.colorScheme = normalizedMode;
}

/** Which theme to show: the chosen one, or the light/dark pair when following the OS. */
export function resolveThemeId(
  savedThemeId: string,
  ui: Pick<UiSettings, "follow_system_theme" | "light_theme" | "dark_theme">,
  systemDark: boolean
): string {
  if (!ui.follow_system_theme) return savedThemeId;
  return systemDark ? ui.dark_theme : ui.light_theme;
}

/**
 * Interface zoom. In the desktop app this is the webview's own zoom (layout, hit-testing
 * and floating menus all stay correct); in a plain browser preview it falls back to CSS zoom.
 */
export async function applyUiScale(percent: number, isTauri: boolean): Promise<void> {
  const factor = Math.min(2, Math.max(0.5, percent / 100));
  if (isTauri) {
    try {
      const { getCurrentWebview } = await import("@tauri-apps/api/webview");
      await getCurrentWebview().setZoom(factor);
      document.documentElement.style.removeProperty("zoom");
      return;
    } catch {
      // fall through to CSS zoom
    }
  }
  document.documentElement.style.setProperty("zoom", factor === 1 ? "" : String(factor));
}

function parseHex(color: string): [number, number, number] | null {
  const m = color.trim().match(/^#([0-9a-f]{3}|[0-9a-f]{6})$/i);
  if (!m) return null;
  const hex = m[1].length === 3 ? m[1].replace(/./g, (c) => c + c) : m[1];
  return [0, 2, 4].map((i) => parseInt(hex.slice(i, i + 2), 16)) as [number, number, number];
}

function luminance([r, g, b]: [number, number, number]): number {
  const lin = (v: number) => {
    const c = v / 255;
    return c <= 0.03928 ? c / 12.92 : ((c + 0.055) / 1.055) ** 2.4;
  };
  return 0.2126 * lin(r) + 0.7152 * lin(g) + 0.0722 * lin(b);
}

/** WCAG contrast ratio of two hex colors, or null when either isn't a plain hex color. */
export function contrastRatio(a: string, b: string): number | null {
  const ca = parseHex(a);
  const cb = parseHex(b);
  if (!ca || !cb) return null;
  const la = luminance(ca);
  const lb = luminance(cb);
  return (Math.max(la, lb) + 0.05) / (Math.min(la, lb) + 0.05);
}
