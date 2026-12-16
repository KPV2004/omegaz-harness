# Changelog

All notable changes to omegaZ. Versions follow [Semantic Versioning](https://semver.org).

## [0.6.0] - 2026-12-16

### Added
- **File & image attachments + clipboard image paste across Chat, Cowork, and Deep Research**:
  - Attach text, code, Markdown, PDF files (up to 20 MB) and images (`png`/`jpeg`/`webp`/`gif`, up to 10 MB, up to 5 per message) via the paperclip button or clipboard paste (`⌘V` / `Ctrl+V`).
  - **Multimodal API support**: OpenAI, Anthropic, Gemini, and Ollama providers receive native multimodal image parts; CLI agents receive validated absolute paths in prompts.
  - **Profile-scoped storage**: files are stored under `~/.omegaz/profiles/<profile>/attachments/` with backend ID/path containment and symlink validation.
  - **Chat**: persists attachment metadata in SQLite sessions (`messages.attachments` migration) and includes attachment names in Markdown exports.
  - **Cowork**: saves task attachments, copies them into `.omegaz/attachments/` inside the sandbox (excluded from changeset/Review), and references them in plan, step, and summary prompts.
  - **Deep Research**: attached text/PDF files become local citation sources in the pipeline, and attached images are sent multimodally to API providers.

## [0.5.4] - 2026-12-14

### Fixed
- **Windows CLI provider discovery & execution**: added `omegaz_core::platform` with `PATHEXT`-aware binary resolution (`.exe` > `.cmd` > `.bat` > `.com`, skipping extensionless POSIX `#!` scripts), OS fallback binary directories (`%APPDATA%\npm`, Ollama, Antigravity, Scoop, Cargo, Bun, Volta, Deno, etc.), npm `.cmd` shim unwrapping to `node.exe` (preventing multiline prompt failures from Rust CVE-2024-24576), and `CREATE_NO_WINDOW` to stop console window flashing.
- **Windows PATH, verbatim paths, pickers & sandbox**: enabled OS-native `PATH` augmentation in `shell_path.rs`, stripped `\\?\` verbatim prefixes from `canonicalize()`, added `-STA` + UTF-8 output encoding + hidden window to Windows file/folder pickers, switched `open_local_file` on Windows to `rundll32 url.dll,FileProtocolHandler`, replaced `/dev/null` hooks path with an empty sandbox dir, and added Windows symlink/copy fallback.
- **Windows permissions & frontend polish**: hardened `permissions.rs` for Windows paths (`\\?\`, case-insensitive prefixes, backslashes, `.exe`/`.cmd`/`.bat`/`.ps1` normalization, Windows risky programs, `%VAR%`, and recursive `del`/`rmdir`/`Remove-Item`), fixed `file:///C:/...` links in `MarkdownRenderer`, unified broad-folder guards (`C:\Users`, `C:\Windows`, UNC roots), and updated shortcut labels to `Ctrl+` on Windows/Linux.

## [0.5.3] - 2026-12-14

### Changed
- **Deep Research redesign**: centered prompt-first hero layout matching Cowork and Chat, integrated `ProviderPicker` and `ModelPicker` wired to `providerOverride` / `modelOverride`, frosted starter topic pills, and a centered 900px opaque reading column for live progress and reports with `New research`, `Copy`, and `Save to Knowledge` actions.
- **Collapsed Sidebar Rail redesign**: hover-to-expand `Ωz` brand mark, accented Quick Ask trigger, grouped navigation with hairline dividers, live Cowork status dot, instant floating right-side tooltips, and a compact profile switcher avatar above Settings.

## [0.5.2] - 2026-12-13

### Fixed
- **Cowork Full mode safe pipelines & quoted regexes**: replaced naive substring checking with quote-aware shell segment/word parsing in `permissions.rs` so safe pipes and chains inside the sandbox (e.g. `find ... | sort`, `grep ... | head -n 60`, `rg -n "a|b" ...`, `cargo fmt --check && cargo test`) run automatically without prompting, while `curl`, `wget`, `sudo`, `git push`, redirects, command substitution, and paths outside the sandbox still ask.

## [0.5.1] - 2026-12-13

### Added
- **Auto-maintained `knowledge/index.md`**: automatically generated and updated on create, edit, delete, import, sync, and Deep Research Save to Knowledge (preserving custom user-authored `index.md` files).
- **Semantic embeddings in `omegaz rag-index`**: matches the desktop app's sync pipeline and reports whether hybrid semantic search or keyword-only mode is active.

### Changed
- **Knowledge page redesign**: centered 900px opaque reader column, modal New Wiki Page dialog, dynamic Connections panel (shown only when links/backlinks/sources exist), file-type icons, relative timestamps, and Ask AI moved to the page header.
- **Compact Model Picker pills**: strips long OpenCode router/provider prefixes on the trigger button (keeping full IDs in tooltips and the menu) and truncates cleanly with ellipsis without clipping the chevron.
- **Clarified permission UI & prompts**: `PermissionCard` labels auto-allowed items as `auto-allowed` instead of always saying `saved rule`, and the Cowork sandbox system prompt now matches the selected permission level (`ReadOnly` / `Ask` / `Half` / `Full`).

### Fixed
- **All 9 confirmation dialogs on macOS**: replaced `window.confirm()` (which silently returned `false` in Tauri WKWebView) with an in-app `ConfirmDialog` portaled to `document.body` above floating menus, fixing Knowledge Delete, Cowork Full permission selection, Discard all / Overwrite / Finish, Reset theme, Delete profile, Uninstall mod, and unsaved editor tab close.
- **OpenCode ACP permission defaults**: tightened `OPENCODE_CONFIG_CONTENT` to default-ask (`"*": "ask"`) for non-read tools while keeping read-only tools (`read`, `grep`, `glob`, `list`) allowed.

## [0.5.0] - 2026-12-13

### Added
- **Cowork permission levels**, chosen per task next to the pace:
  - **Read only:** no file changes and no commands.
  - **Ask:** every edit and command asks, even ones you always allowed.
  - **Half:** the default and the old behaviour. Edits in the sandbox run without asking; commands ask unless always allowed.
  - **Full:** edits and commands in the sandbox run without asking. `sudo` and similar, `git push` / publish, chained or redirected commands, `$` or `~`, `rm -r` of everything, and paths outside the sandbox still ask. Full needs the sandbox (without it the task runs as Half), asks for confirmation, and shows a warning chip on the task.
- **Cowork files panel**, docked next to the timeline (toggle with **Files**):
  - **The tree:** the sandbox copy (or the project, read-only, before the first step) with file-type icons, indent guides, A / M / D markers, an "edited by you" tag, Changed only, and a search box that covers the whole folder.
  - **Open a file at full width:** view or edit it in the sandbox copy (⌘S). It is read-only while the agent works, and a save is refused if the agent changed the file since you opened it.
  - **Diff:** against the task's start or your project now, side by side or inline.
- **Apply part of a file in Review:** a file with several changes lists them, each with "Apply this part". The rest stays in review, and a conflict leaves nothing half-applied.
- **"Edited by you"** marks in Review for files you changed in the Files panel.

### Changed
- **The editor and diff use CodeMirror 6**, loaded only when a file is opened, so the main bundle doesn't grow.

### Removed
- **The "Trusted" pace.** The backend never read it, so it behaved exactly like "Run all steps". What the agent may do is now the permission level.

### Fixed
- **A flaky test:** parallel mods tests could share a temp folder (macOS clocks have microsecond precision).

## [0.4.2] - 2026-12-13

### Changed
- **Unified Provider Picker in Cowork**: replaced the native `<select>` dropdown in Cowork with the same themed `ProviderPicker` component used in Chat (icons, strict-privacy indicators, and full Local CLI + Ollama + Cloud API list).
- **GUI Workspace Picker in Chat**: replaced the manual path input in Chat with the same native OS `Choose Folder…` dialog, shared `Recent folders` list, and `Clear workspace` action used in Cowork.

## [0.4.1] - 2026-12-13

### Added
- **Live hot-reload for Mods and Themes**: a lightweight watcher monitors `~/.omegaz/mods` and `~/.omegaz/themes` (with a window-focus fallback) and applies theme edits, new mods, and custom mod UI panels immediately without restarting the app.

### Changed
- **Keyless web search for Deep Research**: replaced Tavily/Brave/Exa API-key search providers with keyless DuckDuckGo HTML search so Deep Research works out of the box with zero setup. Existing `config.toml` files remain compatible (`search_provider = "none"` still disables web search).

### Fixed
- **Cowork & Chat workspace safety**: reject `/` and other overly broad folders (top-level `/Users`, `$HOME`) in Cowork task creation, execution, and sandbox copying, stop auto-filling `/` when opened from Finder or the Dock, and scope Chat `@` file search to the active Chat workspace.

## [0.4.0] - 2026-12-13

### Added
- **Deep research**: a new Research page.
  - **How it works:** the question is split into sub-questions, which are researched on the web in parallel. A critic looks for gaps (up to 2 extra rounds), then a report is written from the evidence only, with `[n]` citations and a generated source list.
  - **Live progress:** shows each sub-question, its search queries, the pages read and the claims found.
  - **Save to Knowledge:** writes the report, with front matter, to `knowledge/research/`.
  - **Web search:** Tavily, Brave or Exa. Keys come from environment variables, and `[research]` in config picks the provider. Strict profiles can't use it.
- **Cowork verification gate**: after the last step, the project's checks run in the sandbox.
  - **Which checks:** `.omegaz/verify.toml` from the real project, or detected (`cargo test`, `npm test` / `npm run build`).
  - **Approval:** each command asks first, and "Always allow" rules apply.
  - **On failure:** a fix step is added with the error summary (up to 2 attempts). After that, the task goes to review flagged as failed.
- **Dev tools for model APIs** (Ollama, Anthropic, OpenAI, Gemini) when a workspace is set: `read_file_range`, `search_code`, `git_status`, `git_diff` and `git_log`.
  - **Safety:** read-only, auto-approved, and confined to the workspace.
  - **Also loaded:** the project's `AGENTS.md`, capped at 4k chars.
  - **Cowork:** steps on model APIs can now read the sandbox.
- **Settings → Appearance → Content width** for Chat and Cowork: Comfortable (up to 1040px, the default), Wide (1440px) or Full.
- `AGENTS.md` and `scripts/check.sh` (runs what CI runs; `--fast` for format and tests only).

### Changed
- **Web pages for research and `/research` are read as clean Markdown.** Navigation, headers, footers, sidebars, scripts and forms are dropped; headings, lists, code and links are kept. Pages are chunked by paragraph instead of as one run of words.
- **The Chat and Cowork column grows with the window** instead of a fixed 780px.

### Fixed
- **API keys in `~/.zshrc` now work when omegaZ is opened from Finder or the Dock.** Before, only `PATH` came from the login shell. Now the key variables omegaZ reads are imported too: model API keys, search API keys and any `api_key_env` set in config. Variables already in the environment are left alone.
- **Agent loop:** a tool called again with the same input is stopped after 2 runs per turn. Tool output over 8k chars is cut to its start and end before the model sees it (the UI still shows all of it).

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

[0.5.0]: https://github.com/KPV2004/omegaz-harness/compare/v0.4.2...v0.5.0
[0.4.2]: https://github.com/KPV2004/omegaz-harness/compare/v0.4.1...v0.4.2
[0.4.1]: https://github.com/KPV2004/omegaz-harness/compare/v0.4.0...v0.4.1
[0.4.0]: https://github.com/KPV2004/omegaz-harness/compare/v0.3.0...v0.4.0
[0.3.0]: https://github.com/KPV2004/omegaz-harness/compare/v0.2.0...v0.3.0
[0.2.0]: https://github.com/KPV2004/omegaz-harness/compare/v0.1.0...v0.2.0
[0.1.0]: https://github.com/KPV2004/omegaz-harness/releases/tag/v0.1.0
