#!/usr/bin/env bash
# CI entry point, also runnable locally. `light` runs on pull requests ready for review; `changed` on a draft PR
# (`WIP:`, scripts/ci-mode.sh): the same checks, then only the Rust tests the change touches against $BASE_REF (main
# by default); `full` on main and manual runs; `release` before a release. Playwright runs only in `full` (quarantined
# specs skipped) and `release` (none may be quarantined): a PR never waits on it (docs/continuous-integration.md).
set -euo pipefail
mode="${1:-light}"
cd "$(dirname "$0")/.."
# On the Mac, every mode runs in CI's container: no test may reach the reader's Claude Code (scripts/in-container.sh).
[ -n "${ANVIL_IN_CONTAINER:-}${CI:-}" ] || exec scripts/in-container.sh scripts/ci.sh "$mode"
# The runner shares 16 GB with Forgejo: linking the server's test binaries all at once ran it out (the linker killed by
# SIGKILL, PR #105, 2026-12-08). Four at a time; a reader's own setting wins.
export CARGO_BUILD_JOBS="${CARGO_BUILD_JOBS:-4}"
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
if [ "$mode" = changed ]; then
  base="origin/${BASE_REF:-main}"
  # The UI's own checks when it or its client changed; the specs build the UI themselves (playwright.config.ts).
  if git diff --name-only "$(git merge-base HEAD "$base")" | grep -qE '^(packages/web/|proto/)'; then
    (cd packages/web && npm run check && npm run lint)
  fi
  # The Playwright specs the draft touches run too: its checks are the verifier's evidence, and a sandboxed verifier
  # can't start a browser. The whole suite still runs on main after merge.
  if scripts/test-changed.sh -n "$base" | grep -q 'npx playwright test'; then
    npx playwright install --with-deps chromium webkit
  fi
  scripts/test-changed.sh "$base" || {
    for f in test-results/*/error-context.md test-results/*/server.log; do
      [ -f "$f" ] && { echo "::group::$f"; cat "$f"; echo "::endgroup::"; }
    done
    exit 1
  }
  exit 0
fi

cargo test -p anvil-core -p anvil-server

(cd packages/web && npm run check && npm run lint && npm run test && npm run build)
# The design system: its own dependencies (the UI's check reads its sources), checks and storybook build.
(cd packages/design-system && npm run check && npm run lint && npm test && npm run build)
(cd packages/workbench && npm run check && npm run lint && npm test)

[ "$mode" = light ] && exit 0
# Browser flows: after merge on main, blocking nothing; a release waits on them with nothing quarantined.
if [ "$mode" = release ] && grep -qv '^\s*\(#\|$\)' e2e/quarantine.txt; then
  echo "e2e/quarantine.txt lists specs: fix them before a release." >&2
  exit 1
fi
npx playwright install --with-deps chromium webkit
# A failure prints each failed test's page snapshot: CI keeps no artifacts, and a failure only CI's Linux shows is
# otherwise a guess.
npx playwright test || {
  for f in test-results/*/error-context.md test-results/*/server.log; do
    [ -f "$f" ] && { echo "::group::$f"; cat "$f"; echo "::endgroup::"; }
  done
  exit 1
}
# Each spec file's own server keeps a failure from reaching the next: probes prove it (issue ee9eb70d).
sh scripts/e2e-isolation.test.sh

if [ "$mode" = full ] || [ "$mode" = release ]; then
  cargo clippy -p anvil-app --all-targets -- -D warnings
  if git rev-parse -q --verify HEAD~1 >/dev/null; then
    "$buf" breaking --against '.git#ref=HEAD~1'
  else
    echo "buf breaking: no previous commit, skipped"
  fi
fi
