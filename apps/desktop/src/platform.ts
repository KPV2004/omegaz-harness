export const IS_MAC =
  typeof navigator !== "undefined" &&
  /Mac|iPhone|iPad|iPod/i.test(navigator.platform || navigator.userAgent);

export const MOD_KEY = IS_MAC ? "⌘" : "Ctrl+";
export const MOD_SHIFT = IS_MAC ? "⌘⇧" : "Ctrl+Shift+";

/**
 * Rejects whole-disk roots, home shorthand, UNC roots, and top-level OS
 * directories so they are never offered or saved as a project workspace.
 */
export function isTooBroadFolder(dir: string): boolean {
  const normalized = dir.trim().replace(/[\\/]+$/, "");
  if (!normalized || normalized === "/" || normalized === "~") return true;
  // Windows drive root (e.g. "C:", "C:\")
  if (/^[A-Za-z]:$/.test(normalized)) return true;
  // UNC server or share root (e.g. "\\host" or "\\host\share")
  if (/^\\\\[^\\/]+(?:[\\/][^\\/]+)?$/.test(normalized)) return true;
  // Top-level Unix system directories
  if (
    /^\/(Users|home|Volumes|mnt|media|opt|var|tmp|etc|usr|System|Library|bin|sbin|dev|proc|sys|root|Applications)$/i.test(
      normalized
    )
  ) {
    return true;
  }
  // Top-level Windows system directories
  if (
    /^[A-Za-z]:[\\/](Users|Windows|Program Files|Program Files \(x86\)|ProgramData)$/i.test(
      normalized
    )
  ) {
    return true;
  }
  return false;
}

/**
 * Trims trailing `/` and `\` and returns the last path segment across both
 * POSIX and Windows separators.
 */
export function pathBasename(path: string): string {
  const trimmed = path.replace(/[\\/]+$/, "");
  if (!trimmed) return path ? "/" : "";
  const parts = trimmed.split(/[\\/]/).filter(Boolean);
  return parts[parts.length - 1] || trimmed;
}
