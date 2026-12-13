#!/usr/bin/env bash
# One command that proves a change: the same checks CI runs (.github/workflows/ci.yml).
#   scripts/check.sh          everything
#   scripts/check.sh --fast   skip clippy and the frontend build
set -euo pipefail
cd "$(dirname "$0")/.."

fast=false
[[ "${1:-}" == "--fast" ]] && fast=true

step() { printf '\n\033[1m==> %s\033[0m\n' "$1"; }

step "cargo fmt --check"
cargo fmt --all -- --check

if ! $fast; then
  step "frontend build (typecheck + bundle; the desktop crate embeds dist/)"
  (cd apps/desktop && { [[ -d node_modules ]] || npm ci; } && npm run build)

  step "cargo clippy"
  cargo clippy --workspace --all-targets
fi

step "cargo test"
cargo test --workspace

printf '\n\033[32mAll checks passed.\033[0m\n'
