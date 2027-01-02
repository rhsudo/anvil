#!/usr/bin/env bash
# CI entry point, also runnable locally. `light` runs on pull requests ready for review (a `WIP:` one runs nothing:
# .forgejo/workflows/pr.yml); `full` on main and manual runs; `release` before a release. Playwright runs only in
# `release` (nothing may be quarantined) and on its own schedule (scripts/ci-browser.sh): no PR and no push waits on it
# (docs/continuous-integration.md).
set -euo pipefail
mode="${1:-light}"
cd "$(dirname "$0")/.."
# On the Mac, every mode runs in CI's container: no test may reach the reader's Claude Code (scripts/in-container.sh).
[ -n "${ANVIL_IN_CONTAINER:-}${CI:-}" ] || exec scripts/in-container.sh scripts/ci.sh "$mode"
# The runner shares 16 GB with Forgejo: linking the server's test binaries all at once ran it out (the linker killed by
# SIGKILL, PR #105, 2026-12-08). Four at a time; a reader's own setting wins.
export CARGO_BUILD_JOBS="${CARGO_BUILD_JOBS:-4}"
# Most of the server's tests wait on processes and timers, not on the processor: 16 at once take under 5 min where 8 take
# 8 (8 cores, 16 GB). At 32 a few fail now and then under the load (ANVIL-441).
export RUST_TEST_THREADS="${RUST_TEST_THREADS:-16}"
buf=packages/web/node_modules/.bin/buf

# The root's too: the kit's pi extension tests (run by the UI's) resolve sandbox-runtime from it.
npm ci
(cd packages/web && npm ci)
(cd packages/design-system && npm ci)
# The workbench: its own dependencies (monaco-vscode-api), which the UI's build reads from there.
(cd packages/workbench && npm ci)

# Proto-first: the committed TS client must match the proto.
(cd packages/web && npm run -s gen)
git diff --exit-code -- packages/web/src/client
"$buf" lint

# Ghostty's VT library (libghostty-vt, agent terminals) builds only with Zig 0.15.2, which scripts/ci-setup.sh puts in
# ~/.cargo/bin. Locally, .envrc already does (docs/continuous-integration.md).
[ "$(zig version 2>/dev/null)" != 0.15.2 ] && export PATH="$HOME/.cargo/bin/zig-0.15.2:$PATH"

cargo fmt --all --check
# The app needs WebKit's dev packages, which only full CI installs; its clippy runs below.
cargo clippy --workspace --exclude anvil-app --all-targets -- -D warnings
# The workbench's server, for crates/server/tests/workbench.rs: unpacked into target/, so the Rust cache keeps it.
scripts/fetch-workbench-server.sh
# The built app runs away from its source: no runtime code may bake the checkout's path in.
if git grep -n 'CARGO_MANIFEST_DIR' -- crates/core/src crates/server/src crates/desktop/src; then
  echo "runtime code above names the checkout (CARGO_MANIFEST_DIR); the app must not depend on it" >&2
  exit 1
fi
# Forgejo stays behind the Forge trait: no code outside forge/ and forgejo/ names its client or reads its token.
scripts/forge-guard.sh
# The guard's own test: a probe outside forge/ must make it fail, so it can't quietly stop catching anything.
bash scripts/forge-guard.test.sh
# What the workflows run and in which order, and what test-changed.sh plans.
bash scripts/pr-workflow.test.sh
bash scripts/commit-credit.test.sh
# The Mac app's local signing, on stand-ins for macOS's tools.
bash scripts/sign-app.test.sh
# The workbench server's fetch: the published build, unchanged, and never an older one, on a stand-in curl.
bash scripts/fetch-workbench-server.test.sh
# Copilot's build stops on a patch that no longer fits and on a licence that isn't permissive, on stand-in sources.
bash scripts/build-copilot.test.sh
# The container wrapper refuses files swapped for links, on stand-ins for Docker and act.
ANVIL_IN_CONTAINER=1 ANVIL_SKIPPED="${ANVIL_SKIPPED:-/dev/null}" sh scripts/in-container.test.sh

# anvil-server compiles twice, as a library and with its unit tests, at over 7 GB each: together they ran the runner out
# of memory (rustc killed by SIGKILL, ANVIL-515). The library, and the integration tests that link it, go first.
cargo test -p anvil-core -p anvil-server --test server --no-run
cargo test -p anvil-core -p anvil-server

(cd packages/web && npm run check && npm run lint && npm run test && npm run build)
# The design system: its own dependencies (the UI's check reads its sources), checks and storybook build.
(cd packages/design-system && npm run check && npm run lint && npm test && npm run build)
(cd packages/workbench && npm run check && npm run lint && npm test)

[ "$mode" = light ] && exit 0
# A release waits on the browser flows, with nothing quarantined; main's run on a schedule (browser.yml).
if [ "$mode" = release ]; then
  if grep -qv '^\s*\(#\|$\)' e2e/quarantine.txt; then
    echo "e2e/quarantine.txt lists specs: fix them before a release." >&2
    exit 1
  fi
  scripts/ci-browser.sh
fi

if [ "$mode" = full ] || [ "$mode" = release ]; then
  cargo clippy -p anvil-app --all-targets -- -D warnings
  cargo test -p anvil-app
  if git rev-parse -q --verify HEAD~1 >/dev/null; then
    "$buf" breaking --against '.git#ref=HEAD~1'
  else
    echo "buf breaking: no previous commit, skipped"
  fi
fi
