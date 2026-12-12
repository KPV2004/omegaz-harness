# Changelog

All notable changes to omegaZ. Versions follow [Semantic Versioning](https://semver.org).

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

[0.2.0]: https://github.com/KPV2004/omegaz-harness/compare/v0.1.0...v0.2.0
[0.1.0]: https://github.com/KPV2004/omegaz-harness/releases/tag/v0.1.0
