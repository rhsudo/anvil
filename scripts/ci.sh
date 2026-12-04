#!/usr/bin/env bash
# CI entry point, also runnable locally. `light` runs on pull requests; `full` on main and manual runs.
set -euo pipefail
mode="${1:-light}"
cd "$(dirname "$0")/.."
buf=ui/node_modules/.bin/buf

scripts/check-banned.sh
(cd ui && npm ci)

# Proto-first: the committed TS client must match the proto.
(cd ui && npm run -s gen)
git diff --exit-code -- ui/src/client
"$buf" lint

cargo fmt --all --check
cargo clippy --all-targets -- -D warnings
cargo test -p anvil-core -p anvil-server

(cd ui && npm run check && npm run lint && npm run test && npm run build)

# Browser flows run on PRs too, so a PR cannot merge green and break main.
npm ci
npx playwright install --with-deps chromium
# A port per run: concurrent runs share the runner's network (playwright.config.ts).
ANVIL_E2E_PORT="${ANVIL_E2E_PORT:-$((20000 + RANDOM % 20000))}" npx playwright test

if [ "$mode" = full ]; then
  if git rev-parse -q --verify HEAD~1 >/dev/null; then
    "$buf" breaking --against '.git#ref=HEAD~1'
  else
    echo "buf breaking: no previous commit, skipped"
  fi
fi
