import type { IconName } from "./Icon";

/**
 * Icon and colour tone for an entry in the Cowork file tree. Tones are CSS classes
 * (`cf-tone-*` in styles.css) with separate light / dark colours.
 */
export interface FileVisual {
  icon: IconName;
  tone: string;
}

/** Whole file names that get their own look. */
const BY_NAME: Record<string, FileVisual> = {
  "package.json": { icon: "package", tone: "js" },
  "package-lock.json": { icon: "lock", tone: "muted" },
  "pnpm-lock.yaml": { icon: "lock", tone: "muted" },
  "yarn.lock": { icon: "lock", tone: "muted" },
  "cargo.toml": { icon: "package", tone: "rust" },
  "cargo.lock": { icon: "lock", tone: "muted" },
  "go.mod": { icon: "package", tone: "go" },
  "go.sum": { icon: "lock", tone: "muted" },
  "pyproject.toml": { icon: "package", tone: "py" },
  "requirements.txt": { icon: "package", tone: "py" },
  dockerfile: { icon: "package", tone: "config" },
  makefile: { icon: "terminal", tone: "shell" },
  license: { icon: "file-text", tone: "muted" },
  "license.md": { icon: "file-text", tone: "muted" },
  ".gitignore": { icon: "git-branch", tone: "git" },
  ".gitattributes": { icon: "git-branch", tone: "git" },
  ".env": { icon: "key", tone: "env" },
  "agents.md": { icon: "sparkles", tone: "md" },
  "claude.md": { icon: "sparkles", tone: "md" },
};

/** By extension (lower case, without the dot). */
const BY_EXT: Record<string, FileVisual> = {
  rs: { icon: "file-code", tone: "rust" },
  ts: { icon: "file-code", tone: "ts" },
  tsx: { icon: "file-code", tone: "ts" },
  mts: { icon: "file-code", tone: "ts" },
  js: { icon: "file-code", tone: "js" },
  jsx: { icon: "file-code", tone: "js" },
  mjs: { icon: "file-code", tone: "js" },
  cjs: { icon: "file-code", tone: "js" },
  py: { icon: "file-code", tone: "py" },
  go: { icon: "file-code", tone: "go" },
  java: { icon: "file-code", tone: "rust" },
  kt: { icon: "file-code", tone: "style" },
  swift: { icon: "file-code", tone: "rust" },
  c: { icon: "file-code", tone: "ts" },
  h: { icon: "file-code", tone: "ts" },
  cpp: { icon: "file-code", tone: "ts" },
  cs: { icon: "file-code", tone: "style" },
  rb: { icon: "file-code", tone: "git" },
  php: { icon: "file-code", tone: "style" },
  vue: { icon: "file-code", tone: "go" },
  svelte: { icon: "file-code", tone: "rust" },
  json: { icon: "file-json", tone: "json" },
  jsonc: { icon: "file-json", tone: "json" },
  toml: { icon: "sliders", tone: "config" },
  yaml: { icon: "sliders", tone: "config" },
  yml: { icon: "sliders", tone: "config" },
  ini: { icon: "sliders", tone: "config" },
  conf: { icon: "sliders", tone: "config" },
  md: { icon: "file-text", tone: "md" },
  mdx: { icon: "file-text", tone: "md" },
  txt: { icon: "file-text", tone: "muted" },
  pdf: { icon: "file-text", tone: "git" },
  css: { icon: "palette", tone: "style" },
  scss: { icon: "palette", tone: "style" },
  less: { icon: "palette", tone: "style" },
  html: { icon: "globe", tone: "html" },
  htm: { icon: "globe", tone: "html" },
  svg: { icon: "image", tone: "image" },
  png: { icon: "image", tone: "image" },
  jpg: { icon: "image", tone: "image" },
  jpeg: { icon: "image", tone: "image" },
  gif: { icon: "image", tone: "image" },
  webp: { icon: "image", tone: "image" },
  ico: { icon: "image", tone: "image" },
  icns: { icon: "image", tone: "image" },
  sh: { icon: "terminal", tone: "shell" },
  bash: { icon: "terminal", tone: "shell" },
  zsh: { icon: "terminal", tone: "shell" },
  ps1: { icon: "terminal", tone: "shell" },
  sql: { icon: "database", tone: "db" },
  db: { icon: "database", tone: "db" },
  sqlite: { icon: "database", tone: "db" },
  lock: { icon: "lock", tone: "muted" },
  log: { icon: "file-text", tone: "muted" },
};

const FILE: FileVisual = { icon: "file", tone: "muted" };

export function folderVisual(open: boolean): FileVisual {
  return { icon: open ? "folder-open" : "folder", tone: "folder" };
}

export function fileVisual(name: string): FileVisual {
  const lower = name.toLowerCase();
  if (BY_NAME[lower]) return BY_NAME[lower];
  if (lower.startsWith(".env")) return BY_NAME[".env"];
  if (lower.startsWith("readme")) return { icon: "book", tone: "md" };
  if (lower.startsWith("dockerfile")) return BY_NAME.dockerfile;
  // tests read differently from the code they test
  if (/(\.|_)(test|spec)\.[a-z]+$/.test(lower) || /^test_.*\.py$/.test(lower)) {
    const ext = lower.slice(lower.lastIndexOf(".") + 1);
    return { icon: BY_EXT[ext]?.icon ?? "file-code", tone: "test" };
  }
  const dot = lower.lastIndexOf(".");
  if (dot > 0) {
    const hit = BY_EXT[lower.slice(dot + 1)];
    if (hit) return hit;
  }
  return FILE;
}
