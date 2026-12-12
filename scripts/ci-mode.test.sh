#!/usr/bin/env bash
# Checks scripts/ci-mode.sh and its wiring in the PR workflow. Run: bash scripts/ci-mode.test.sh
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
grep -q 'PR_TITLE: ${{ github.event.pull_request.title }}' "$wf" || { echo "$wf: no PR_TITLE in env" >&2; fail=1; }
grep -q 'scripts/ci.sh "$(scripts/ci-mode.sh)"' "$wf" || { echo "$wf: the mode isn't from ci-mode.sh" >&2; fail=1; }
# The title is untrusted: it must never be pasted into a run line.
if grep -n 'run:.*github.event.pull_request.title' "$wf"; then echo "$wf: title in a run line" >&2; fail=1; fi
grep -q '"$mode" = changed' scripts/ci.sh || { echo "scripts/ci.sh: no changed mode" >&2; fail=1; }
exit $fail
