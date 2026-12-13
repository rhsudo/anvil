#!/bin/sh
# Proves e2e/anvil.ts's isolation (issue ee9eb70d): e2e/isolation/a-leaves.spec.ts adds a repository and times out
# before cleaning up; the test after it in that file and e2e/isolation/b-clean.spec.ts must still see none.
# Run after the UI and server are built (Playwright's global setup builds them).
set -u
out=$(ANVIL_E2E_PROBE=1 npx playwright test e2e/isolation --reporter=line 2>&1)
echo "$out" | grep -q '1 failed' || { echo "$out"; echo "e2e isolation: the timing-out probe didn't fail alone" >&2; exit 1; }
echo "$out" | grep -q 'adds a repository, then times out' || { echo "$out"; echo "e2e isolation: the wrong probe failed" >&2; exit 1; }
echo "$out" | grep -q '2 passed' || { echo "$out"; echo "e2e isolation: state leaked past a timed-out test" >&2; exit 1; }
echo "e2e isolation: a timed-out test left nothing behind"
