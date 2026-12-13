# AGENTS.md

omegaZ: a local-first desktop harness around AI coding agents. Rust core + CLI, Tauri 2 + React 19 desktop app.

## Layout
- `crates/omegaz-core`: everything that isn't UI: config/profiles, privacy and redaction, LLM providers (`llm/`), agent loop (`agent.rs`), tools (`tools.rs`, `dev_tools.rs`), mods (`mods/`), RAG (`rag/`), Cowork (`cowork.rs`, `cowork/sandbox.rs`), research, usage.
- `crates/omegaz-cli`: the `omegaz` binary.
- `apps/desktop/src-tauri`: Tauri commands (`commands.rs` is the big one), Cowork runner, permissions, mod market.
- `apps/desktop/src`: React UI; one stylesheet, `styles.css`, themed through CSS variables.

## Verify a change
- `scripts/check.sh`: fmt, frontend build, clippy, tests (what CI runs). `scripts/check.sh --fast` skips clippy and the build.
- Run `cargo fmt --all` before committing; CI fails on formatting.
- Run the desktop app with `cd apps/desktop && npm run tauri dev`.

## Rules
- Tests use mock providers and temp dirs. Never call a real LLM API, and never read keys or data from `~/.omegaz` in tests.
- One task = one branch (`feature/...`, `fix/...`). PRs are squash-merged after green CI.
- Built-in themes live in two places: `crates/omegaz-core/src/themes.rs` (the real ones) and `FALLBACK_THEMES` in `apps/desktop/src/theme.ts`. Change both.
- `config.toml` must keep loading old files: new fields need serde defaults.
- Don't edit generated files: `apps/desktop/src-tauri/gen/`, `target/`, or the icon PNGs (regenerate them from `icons/icon.svg` with `npx tauri icon`).
- Releases: bump the version in `Cargo.toml`, `cargo update -w`, `package.json`, `package-lock.json` and `tauri.conf.json`; add a `CHANGELOG.md` entry; tag `vX.Y.Z` after merge.
