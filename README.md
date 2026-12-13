<div align="center">

<img src="apps/desktop/src-tauri/icons/128x128@2x.png" width="112" alt="omegaZ icon" />

# omegaZ (Ωz)

**A local-first harness for AI agents.** Bring the coding agents you already use (Claude Code, Antigravity, Gemini CLI, OpenCode) or any API / local model, and get one calm desktop app around them: profiles, knowledge, mods, a sandbox, and an Allow / Deny prompt for everything they touch.

[![CI](https://github.com/KPV2004/omegaz-harness/actions/workflows/ci.yml/badge.svg)](https://github.com/KPV2004/omegaz-harness/actions/workflows/ci.yml)
![Rust 2024](https://img.shields.io/badge/rust-2024_edition-orange)
![Tauri 2](https://img.shields.io/badge/tauri-2-24c8db)
![React 19](https://img.shields.io/badge/react-19-61dafb)

</div>

<p align="center">
  <img src="docs/screenshots/cowork-running.png" width="820" alt="A Cowork task running: plan, live activity and a permission prompt" />
</p>

---

## Why omegaZ

Agent CLIs are powerful, but each one has its own login, its own config, its own idea of what it may change on your disk. omegaZ sits **around** them instead of replacing them:

- **One place to talk to every agent.** Switch between Claude Code, Antigravity (`agy`), Gemini CLI, OpenCode, Ollama, and the Anthropic / OpenAI / Gemini APIs per message or per profile.
- **You approve what they do.** File writes and shell commands show up as an Allow / Deny card with a diff or the exact command, for *every* CLI agent (Claude Code's stdio permission protocol, and the [Agent Client Protocol](https://agentclientprotocol.com) for the others).
- **Nothing reaches your project unreviewed.** Cowork tasks run in a sandbox copy; you review the changeset file by file and apply what you want.
- **Profiles keep worlds apart.** `company`, `personal`, `study` (or your own): each has its own agent, model, knowledge base and privacy level. Strict profiles only talk to the providers you allow, and API keys, tokens and passwords you type are redacted before anything leaves your machine.

## Features

### Chat
- Streams answers with a live **activity log**: which file the agent reads, which command it runs, what failed and why.
- **Workspace folder** per profile; agents run inside it, and proposed diffs get an **Apply / Undo** button (`git apply`, all-or-nothing).
- `@` mentions for mods and files, `/` commands, **Knowledge** toggle for retrieval from your notes.
- **Esc** stops a running answer, like the Stop button.
- Model APIs (Ollama, Anthropic, OpenAI, Gemini) get read-only **dev tools** in the workspace (`read_file_range`, `search_code`, `git_status` / `git_diff` / `git_log`) and the project's `AGENTS.md`. CLI agents already bring their own.
- The agent loop stops identical repeated tool calls, and cuts very long tool output down to its start and end before the model sees it.

### Allow / Deny, safely
- A permission card never steals a plain Enter: it doesn't take focus while you are typing, and **⌘Enter** (Ctrl+Enter) allows, **Esc** denies.
- **Always allow** says exactly what it will remember before you click, for example `"npm test" with any arguments, in profile "company"`. Rules are listed and removable in Settings → Permissions.

<p align="center"><img src="docs/screenshots/chat.png" width="760" alt="Chat with activity log" /></p>

### Cowork: hand off a multi-step task
1. **Brief** – describe the goal, pick the folder, agent and rules (or start from a template for coding, data/SQL, research or learning), and how much the agent may do on its own: **Read only**, **Ask** (everything asks), **Half** (edits in the sandbox are free, commands ask) or **Full** (edits and commands in the sandbox run without asking; `sudo`, `git push`, chained commands and anything outside the sandbox still ask).
2. **Plan** – the agent proposes steps; edit, reorder or add steps before starting.
3. **Work** – steps run in the **background** (switch pages, it keeps going) inside a **sandbox copy** of your project. Steer it mid-way, pause or stop at any time. The status shows **Waiting for you** while a permission prompt is open, and a system notification tells you when it needs you (can be turned off in Settings → General).
4. **Verify** – if the sandbox changed, the project's checks run there: `.omegaz/verify.toml` in your project, or detected (`cargo test`, `npm test` / `npm run build`). Commands follow the task's permission level. A failure becomes a "fix" step with the error summary, up to 2 attempts.
5. **Review** – the verification result, then every changed file as a diff: **Apply** or **Discard** one by one (a discard can be undone for a few seconds), or apply **part of a file** change by change. If you edited a file meanwhile, omegaZ reports a conflict instead of overwriting it.

**Files panel** – next to the timeline, the task's file tree (with file-type icons, A / M / D markers and a search box) shows what the agent touches as it works. Open a file to read it, edit it in the sandbox copy (⌘S; refused if the agent changed it since you opened it), or diff it against the task's start or your project, side by side or inline.

| Plan | Review |
|---|---|
| <img src="docs/screenshots/cowork-plan.png" alt="Editable plan" /> | <img src="docs/screenshots/cowork-review.png" alt="Changes to review" /> |

### Knowledge (hybrid RAG)
- Drop Markdown, text and PDF files into a profile's knowledge folder (or the Knowledge page).
- **SQLite FTS5 (BM25)** keyword search + **Ollama embeddings** (`bge-m3`), fused with **Reciprocal Rank Fusion**. Documents are chunked before embedding and re-indexed incrementally.
- Wiki pages with `[[wikilinks]]`, backlinks and project scopes; "Ask AI about this page".

### Mods & marketplace
- A mod is a folder with `omegaz-mod.toml`: a system prompt, knowledge files, tools (argv commands) and optionally a UI panel.
- Install from GitHub (`owner/repo[/subdir][@ref]`), discover mods by the `omegaz-mod` topic, pinned to a commit, or **Link a folder** on your computer.
- Before installing you see the build commands (they run as soon as you confirm), the tools, and a link to the source. **Updates** mark build steps and tools that are new or changed, link to the GitHub compare view, and say which "Always allow" grants are dropped.
- Tools from GitHub mods always ask before running until you trust them, and trust is dropped when an update changes a tool's command. Linked mods follow their manifest, and you can force any tool to **Ask first**.
- Mod UI panels run isolated: a sandboxed frame with its own Content Security Policy (inline code only, no network).

### Deep research
- The **Research** page splits a question into sub-questions and researches each on the web **in parallel**: search, read the pages as clean Markdown, keep claims tied to the passage that supports them.
- A **critic** looks for gaps and asks for more searches (up to 2 rounds), then the report is written from that evidence only, with `[n]` citations and a generated source list.
- **Save to Knowledge** stores the report (with front matter) in the profile's knowledge folder, so later chats can find it.
- Search uses Tavily, Brave or Exa: set `TAVILY_API_KEY`, `BRAVE_SEARCH_API_KEY` or `EXA_API_KEY`, or pick one under `[research]` in `config.toml`. Strict profiles can't use web search.

### Data / SQL, research, learning
- Read-only SQL with two guards: an AST check (`sqlparser`) that rejects writes and multi-statements, and a read-only SQLite connection. Schema introspection is fed to the model.
- `summarize` files, PDFs or URLs with clickable `[1]`, `[2]` citations.
- `/learn` notes and **Auto-Learn**: the model proposes reusable notes from a conversation; nothing is saved until you confirm.

### Usage, per provider
Turns, tokens (in / out / cached), latency and estimated API cost, by provider and model, with a daily chart. Subscription CLIs and local models show as such instead of $0.

<p align="center"><img src="docs/screenshots/usage.png" width="700" alt="Usage by provider" /></p>

### Settings, themes & accessibility
- **Appearance**: built-in and custom themes (TOML) with accent, wallpaper and glass. **Match system appearance** switches between a light and a dark theme with the OS. **Interface size** from 90% to 150%. **Content width** for Chat and Cowork: Comfortable, Wide or Full.
- Editing a built-in theme saves a copy; **Reset to default** brings a built-in back. Accent presets meet WCAG AA contrast in both light and dark themes, and the editor shows the contrast of any custom accent.
- Follows OS settings: **Reduce motion** stops decorative animation, **Reduce transparency** / **Increase contrast** make glass panels solid.
- **Profiles**: add and remove them in Settings. Closing Settings with unsaved changes asks first.
- **General**: notifications, the keyboard shortcut list, version and data folder.

### And
Quick Ask (⌘K, global ⌘⇧Space), side-by-side **Compare** across providers, a collapsible sidebar (⌘B). Opened from Finder or the Dock, the app still finds agent CLIs installed with Homebrew, npm and similar, because it takes `PATH` from your login shell.

## Architecture

```mermaid
flowchart LR
  subgraph Desktop["apps/desktop (Tauri 2)"]
    UI["React 19 UI<br/>Chat · Cowork · Knowledge · Mods · Usage"]
    CMD["Tauri commands<br/>stream events · permission broker · Cowork runner"]
    UI <-- "IPC + channels" --> CMD
  end
  CLI["crates/omegaz-cli<br/>omegaz REPL & commands"]
  CORE["crates/omegaz-core"]
  CMD --> CORE
  CLI --> CORE
  CORE --> P["LLM providers<br/>CLI agents (stream-json / ACP)<br/>Ollama · Anthropic · OpenAI · Gemini"]
  CORE --> K["Knowledge<br/>SQLite FTS5 + embeddings"]
  CORE --> M["Mods<br/>~/.omegaz/mods"]
  CORE --> S["Cowork sandbox<br/>copy + private git baseline"]
```

| Crate / app | What lives there |
|---|---|
| `crates/omegaz-core` | config & profiles, privacy / redaction, LLM providers (`llm/`), ACP client, agent loop, mods & marketplace, RAG (`rag/`), Cowork (`cowork/`, sandbox), SQL guard & runner, patch apply, usage metering |
| `crates/omegaz-cli` | the `omegaz` binary: REPL and one-shot commands |
| `apps/desktop` | Tauri 2 shell (`src-tauri/`) and the React UI (`src/`) |

Everything is stored locally under `~/.omegaz/` (config, profiles, knowledge, mods, themes, SQLite databases).

## Getting started

### Prerequisites
- **Rust** (stable, 2024 edition) and **Node.js 20+**
- `git` (used for patches and the Cowork sandbox)
- At least one agent or model: e.g. [Claude Code](https://docs.anthropic.com/claude/docs/claude-code), Antigravity (`agy`), Gemini CLI, OpenCode, or [Ollama](https://ollama.com)
- Linux only: the [Tauri system packages](https://tauri.app/start/prerequisites/) (`libwebkit2gtk-4.1-dev` etc.)

### Desktop app
```bash
cd apps/desktop
npm install
npx tauri dev        # run in development
npx tauri build      # build an installer
```

### CLI
```bash
cargo install --path crates/omegaz-cli   # installs `omegaz`
omegaz init                              # create ~/.omegaz with default profiles
omegaz providers                         # detect installed agent CLIs
omegaz chat                              # interactive REPL
omegaz ask "explain this repo" --provider claude-code
```

<details>
<summary>More CLI commands</summary>

| Command | What it does |
|---|---|
| `omegaz doctor` | check config, profiles and local tools |
| `omegaz mod list \| install owner/repo \| trust \| search <query>` | manage mods and the marketplace |
| `omegaz search <text>` | search the current repo (respects `.gitignore`) |
| `omegaz sql-check "<sql>"` / `omegaz sql-run <db> "<sql>"` | read-only SQL guard / runner |
| `omegaz -p company ask "…"` | use another profile for one command |
| `omegaz summarize <file\|url> -q "<question>"` | summary with clickable `[1]`, `[2]` citations |
| `omegaz learn "<title>" "<content>" --tag rust` | save a note to the profile's knowledge |
| `omegaz rag-index` / `omegaz rag-search <query>` | build / query the knowledge index |

</details>

### Optional: semantic search
```bash
ollama pull bge-m3   # or use the "Install" button on the Knowledge page
```
Without it, Knowledge falls back to keyword (BM25) search.

## Development

```bash
scripts/check.sh          # what CI runs: fmt check, frontend build, clippy, tests
scripts/check.sh --fast   # fmt check + tests only
cargo fmt --all           # fix formatting before committing
```

Coding agents working in this repo: see [`AGENTS.md`](AGENTS.md).

### CI / CD
- **CI** (`.github/workflows/ci.yml`) on every push and pull request: frontend typecheck & build, `cargo fmt --check`, and clippy + tests on Linux and macOS.
- **Release** (`.github/workflows/release.yml`) on a `v*` tag: builds the desktop app for macOS (universal), Linux and Windows with `tauri-action`, plus the `omegaz` CLI, and attaches everything to a draft GitHub release.

```bash
git tag vX.Y.Z && git push origin vX.Y.Z    # then publish the draft release
```

## Privacy & safety notes
- Profiles marked **strict** can only use the providers you list. With none chosen, a default list applies: Ollama and the CLI agents.
- API keys, tokens and passwords you type (chat messages, Cowork goals, rules, guidance and plan steps) are replaced with a placeholder before they are sent, in every profile. Files an agent opens by itself are not filtered.
- CLI agents run with your local credentials, in the folder you choose. File writes and commands ask first; "Always allow" rules are scoped per profile (shell commands by their first two words, never for chained commands) and can be removed in Settings → Permissions.
- Cowork sandboxes live in `~/.omegaz/cowork/sandboxes/` and are deleted when you finish a task. Verification reads `.omegaz/verify.toml` from your real project, never from the sandbox the agent can edit.
- Deep research sends search queries to the search provider you configure, and fetches the pages it finds.

---

<sub>Built with Rust, Tauri and React. omegaZ is an independent project and is not affiliated with the makers of the agent CLIs it can drive.</sub>
