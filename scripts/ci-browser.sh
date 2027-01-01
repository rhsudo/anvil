#!/usr/bin/env bash
# The browser flows: every Playwright spec (quarantined ones skipped), or only the specs named. CI runs it on a schedule
# (.forgejo/workflows/browser.yml) and before a release (scripts/ci.sh release); no PR and no push waits on it
# (docs/continuous-integration.md). Usage: scripts/ci-browser.sh [spec…]
set -euo pipefail
cd "$(dirname "$0")/.."
# On the Mac it runs in CI's container: no test may reach the reader's Claude Code (scripts/in-container.sh).
[ -n "${ANVIL_IN_CONTAINER:-}${CI:-}" ] || exec scripts/in-container.sh scripts/ci-browser.sh "$@"
# As in scripts/ci.sh: linking everything at once runs the runner out of memory.
export CARGO_BUILD_JOBS="${CARGO_BUILD_JOBS:-4}"
[ "$(zig version 2>/dev/null)" != 0.15.2 ] && export PATH="$HOME/.cargo/bin/zig-0.15.2:$PATH"
scripts/prepare-worktree.sh
npx playwright install --with-deps chromium webkit
# A failure prints each failed test's page snapshot: CI keeps no artifacts, and a failure only CI's Linux shows is
# otherwise a guess. Printed after each pass: the next one clears test-results/.
failed=0
flows() {
  npx playwright test "$@" && return
  failed=1
  for f in test-results/*/error-context.md test-results/*/server.log; do
    [ -f "$f" ] && { echo "::group::$f"; cat "$f"; echo "::endgroup::"; }
  done
  return 0
}
if [ $# -gt 0 ]; then
  flows "$@"
else
  # Three spec files at once, each on its own Anvil: one at a time takes an hour, the runner's limit on a job. These run
  # alone: the workbench's take 10 GB (in the tests' container), long-log times the page's main thread, and phone-board
  # throws the board with a finger, whose speed is the test.
  alone='(workbench[a-z-]*|long-log|phone-board)\.spec\.ts'
  flows --workers=3 --grep-invert "$alone"
  flows --workers=1 --grep "$alone"
fi
[ $failed = 0 ] || exit 1
# Each spec file's own server keeps a failure from reaching the next: probes prove it (issue ee9eb70d).
sh scripts/e2e-isolation.test.sh
