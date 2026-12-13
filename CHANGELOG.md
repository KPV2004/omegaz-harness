# Changelog

All notable changes to omegaZ. Versions follow [Semantic Versioning](https://semver.org).

## [0.3.0] - 2026-12-13

### Added
- **Settings → General**: Cowork notifications on/off, the keyboard shortcut list, version and data folder.
- **Appearance**:
  - Match system appearance (a light and a dark theme that follow the OS).
  - Interface size from 90% to 150%.
  - "Reset to default" for built-in themes.
  - The contrast of a custom accent, shown in the editor.
- **Profiles**: add and remove profiles in Settings. Privacy modes are explained, including the default provider list a strict profile uses when none are chosen.
- **Mods**:
  - "Link a folder…" in the app.
  - "Ask first" for any tool of a linked mod.
  - The update dialog marks new or changed build steps and tools, links to the GitHub compare view, and lists the "Always allow" grants an update drops.
- **Chat**: Esc stops a running answer. ⌘Enter / Ctrl+Enter allows a permission request.
- The desktop app takes `PATH` from your login shell, so agent CLIs are found when it is opened from Finder or the Dock.

### Changed
- **Mods page**: two tabs, Installed and Browse.
  - Each installed mod shows what it adds to Chat, with Use in Chat and its panel.
  - The built-in Git status panel is collapsed at the bottom.
- **Permission cards**:
  - The Allow button no longer takes focus, so a stray Enter can't approve a command.
  - "Always allow" spells out what it will remember.
- **Cowork**: the status reads "Waiting for you" while a permission prompt is open. Discarding a single file can be undone for 5 seconds.
- **Themes**: saving an edited built-in theme creates a copy instead of overwriting it. Theme IDs come from the name.
- **New app icon**: white, with a black Ω and a gray z.

### Fixed
- **Accessibility**:
  - Muted text and accent presets meet WCAG AA contrast in every built-in theme.
  - Reduce motion stops all decorative animation.
  - Reduce transparency and Increase contrast make glass panels solid.
  - Settings and the mod install dialog keep keyboard focus inside while open.
- **Settings**:
  - Closing with unsaved changes asks first, and an unsaved theme preview no longer stays applied.
  - Esc in a field no longer closes the whole dialog.
- **Mod UI panels**: they now get their own Content Security Policy (no network, inline code only). The app itself runs without one.
- **Cowork plan steps** you edit are redacted for secrets, like the goal, rules and guidance.
- Step durations in Chat read as "2m 05s" instead of raw milliseconds.

## [0.2.0] - 2026-12-13

### Added
- **Usage → Plan remaining**: how much of each subscription agent's plan is left, per 5-hour and weekly window, with reset times.
  - Antigravity via `agy usage --json` (per model group).
  - Claude Code via the rate limits its statusline caches in `~/.claude/statusline/.usage-cache.json`.
  - Gemini CLI, OpenCode, API providers and Ollama explain why there is no number.
- Repository merge rules: pull requests with green CI, squash merges, linear history.

### Fixed
- Cowork / Chat on glass themes and wallpapers: no dark box around the agent's live text, commands in the activity log use a soft tint instead of black bars, step hover is a tint.
- The running Cowork step can be collapsed; live activity shows the latest 5 actions and folds the rest.

## [0.1.0] - 2026-12-12

First release: Rust core + `omegaz` CLI + Tauri/React desktop app.

- Chat with live activity, workspace diffs with Apply / Undo, per-provider usage.
- Allow / Deny permission prompts for Claude Code and ACP agents (Antigravity, Gemini CLI, OpenCode), with per-profile "always allow" rules.
- Cowork: brief, editable plan, background runs in a sandbox copy, file-by-file review.
- Hybrid RAG knowledge (SQLite FTS5 + Ollama embeddings), mods with a GitHub marketplace, read-only SQL guard, citations, /learn.

[0.3.0]: https://github.com/KPV2004/omegaz-harness/compare/v0.2.0...v0.3.0
[0.2.0]: https://github.com/KPV2004/omegaz-harness/compare/v0.1.0...v0.2.0
[0.1.0]: https://github.com/KPV2004/omegaz-harness/releases/tag/v0.1.0
