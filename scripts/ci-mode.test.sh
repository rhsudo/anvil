#!/usr/bin/env bash
# Checks scripts/ci-mode.sh, its wiring in the PR workflow, and that a PR runs only the Playwright specs it touches. Run: bash scripts/ci-mode.test.sh
set -euo pipefail
cd "$(dirname "$0")/.."
fail=0
check() { # title, want
  got=$(PR_TITLE="$1" scripts/ci-mode.sh)
  [ "$got" = "$2" ] || { echo "title [$1]: want $2, got $got" >&2; fail=1; }
}
check 'WIP: the goal' changed
check 'WIP:x' changed
check '[WIP] the goal' changed
check '[WIP' light
check 'the goal' light
check 'WIPx' light
check ' WIP: leading space' light
check '' light
got=$(env -u PR_TITLE scripts/ci-mode.sh)
[ "$got" = light ] || { echo "no title: want light, got $got" >&2; fail=1; }

wf=.forgejo/workflows/pr.yml
grep -q 'types: \[opened, synchronize, reopened, edited\]' "$wf" || { echo "$wf: not run on edited" >&2; fail=1; }
grep -q "github.event.action != 'edited' || !(startsWith(github.event.pull_request.title, 'WIP:')" "$wf" || { echo "$wf: a draft's edit runs the checks" >&2; fail=1; }
# A commit checked once in a mode isn't checked again (a ready PR's description edit): every step after the lookup
# waits on it, and the marker's key holds the mode, so removing WIP: still runs the full checks.
grep -q 'key: ci-passed-${{ steps.mode.outputs.mode }}-${{ github.event.pull_request.head.sha }}' "$wf" || { echo "$wf: no per-mode passed marker" >&2; fail=1; }
after=$(sed -n '/id: passed/,$p' "$wf" | grep -cE '^      - ')
gated=$(sed -n '/id: passed/,$p' "$wf" | grep -c "^      - if: steps.passed.outputs.cache-hit != 'true'")
[ "$after" -gt 1 ] && [ "$gated" -eq $((after - 1)) ] || { echo "$wf: a step after the passed lookup isn't skipped ($gated of $((after - 1)))" >&2; fail=1; }
grep -q 'PR_TITLE: ${{ github.event.pull_request.title }}' "$wf" || { echo "$wf: no PR_TITLE in env" >&2; fail=1; }
grep -q 'scripts/ci.sh "$(scripts/ci-mode.sh)"' "$wf" || { echo "$wf: the mode isn't from ci-mode.sh" >&2; fail=1; }
# The title is untrusted: it must never be pasted into a run line.
if grep -n 'run:.*github.event.pull_request.title' "$wf"; then echo "$wf: title in a run line" >&2; fail=1; fi
grep -q '"$mode" = changed' scripts/ci.sh || { echo "scripts/ci.sh: no changed mode" >&2; fail=1; }

# A draft runs the specs it touches (the verifier's evidence), never the whole suite; light exits before the browser
# flows.
grep -q 'scripts/test-changed.sh "$base"' scripts/ci.sh || { echo "scripts/ci.sh: changed mode skips its touched specs" >&2; fail=1; }
if grep -q 'test-changed.sh --no-e2e' scripts/ci.sh; then echo "scripts/ci.sh: changed mode passes --no-e2e" >&2; fail=1; fi
light=$(grep -n '"$mode" = light ] && exit 0' scripts/ci.sh | cut -d: -f1)
pw=$(grep -n '^npx playwright test' scripts/ci.sh | cut -d: -f1)
[ -n "$light" ] && [ -n "$pw" ] && [ "$light" -lt "$pw" ] || { echo "scripts/ci.sh: light mode reaches Playwright" >&2; fail=1; }

# test-changed runs only changed specs, never the whole suite, and none with --no-e2e. Untracked files count as changed.
probe_spec=e2e/zz-probe.spec.ts probe_shared=crates/server/src/rpc/zz_probe.rs
trap 'rm -f "$probe_spec" "$probe_shared"' EXIT
touch "$probe_shared"
plan=$(scripts/test-changed.sh -n HEAD)
grep -q 'cargo test -q -p anvil-server$' <<<"$plan" || { echo "a shared file: want every server test, got: $plan" >&2; fail=1; }
if grep -q playwright <<<"$plan"; then echo "a shared file ran Playwright: $plan" >&2; fail=1; fi
touch "$probe_spec"
plan=$(scripts/test-changed.sh -n HEAD)
grep -q "npx playwright test $probe_spec" <<<"$plan" || { echo "a changed spec: want it alone, got: $plan" >&2; fail=1; }
if grep -q playwright <<<"$(scripts/test-changed.sh -n --no-e2e HEAD)"; then echo "--no-e2e ran Playwright" >&2; fail=1; fi
exit $fail
