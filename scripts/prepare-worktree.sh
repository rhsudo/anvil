#!/usr/bin/env bash
# What a fresh worktree lacks that the tests need, as CI installs it (scripts/ci.sh): each package's node_modules (npm
# ci when it's missing or older than its package-lock.json) and the workbench server. A no-op, offline, when all is
# there. scripts/test-changed.sh plans it before any tests.
set -euo pipefail
cd "$(dirname "$0")/.."
for dir in . packages/web packages/design-system packages/workbench; do
  if [ "$dir/package-lock.json" -nt "$dir/node_modules/.package-lock.json" ]; then
    echo "npm ci in $dir"
    (cd "$dir" && npm ci --no-audit --no-fund --loglevel=error)
  fi
done
scripts/fetch-workbench-server.sh --if-missing
