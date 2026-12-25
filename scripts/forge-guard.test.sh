#!/usr/bin/env bash
# Checks scripts/forge-guard.sh: it passes on the tree, and fails naming a file outside forge/ that uses Forgejo. Run: bash scripts/forge-guard.test.sh
set -euo pipefail
cd "$(dirname "$0")/.."
fail=0
scripts/forge-guard.sh >/dev/null 2>&1 || { echo "the guard fails on the tree" >&2; fail=1; }
probe=crates/server/src/review/forge_guard_probe.rs
trap 'rm -f "$probe"' EXIT
echo 'use crate::forgejo::host;' >"$probe"
if out=$(scripts/forge-guard.sh 2>&1); then
  echo "the guard passes with $probe using crate::forgejo::host" >&2
  fail=1
fi
echo 'use crate::state_file::StateFile;' >"$probe"
if scripts/forge-guard.sh >/dev/null 2>&1; then
  echo "the guard passes with $probe reading the token's file" >&2
  fail=1
fi
grep -q "$probe" <<<"$out" || { echo "the guard's output doesn't name $probe: $out" >&2; fail=1; }
exit $fail
