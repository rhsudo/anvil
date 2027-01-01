#!/usr/bin/env bash
# Checks the workflows (a WIP PR and an edit run nothing; the run-ci label runs everything but Playwright; Playwright runs only on
# its schedule, in two passes; no run downloads what the cache holds) and what scripts/test-changed.sh plans. Run: bash scripts/pr-workflow.test.sh
set -euo pipefail
cd "$(dirname "$0")/.."
fail=0
wf=.forgejo/workflows/pr.yml
has() { grep -qF -- "$1" "$wf" || { echo "$wf: $2" >&2; fail=1; }; }
# Editing a title or description has no effect on CI: `edited` never comes back. Anvil's label starts a ready PR's run.
if grep -vE '^ *#' "$wf" | grep -n 'edited'; then echo "$wf: a title or description edit starts a run" >&2; fail=1; fi
has '    types: [opened, synchronize, reopened, labeled]' "a ready PR's label starts no run"
has "    if: \${{ !startsWith(github.event.pull_request.title, 'WIP:') && !startsWith(github.event.pull_request.title, '[WIP]') && (github.event.action != 'labeled' || github.event.label.name == 'run-ci') }}" 'a WIP PR, or a label that is not run-ci, runs its job'
# A commit checked once isn't checked again (its label added again, a reopen): every step after the lookup waits on it.
has 'key: ci-passed-light-${{ github.event.pull_request.head.sha }}' 'no passed marker'
# The cache action puts the compression in an entry's version, so the lookup needs zstd as the save has it.
sed '/id: passed/,$d' "$wf" | grep -qE '^      - run: .*apt-get install .*\bzstd\b' || { echo "$wf: the passed lookup runs before zstd is installed, so it never finds the marker" >&2; fail=1; }
after=$(sed -n '/id: passed/,$p' "$wf" | grep -cE '^      - ')
gated=$(sed -n '/id: passed/,$p' "$wf" | grep -c "^      - if: steps.passed.outputs.cache-hit != 'true'")
[ "$gated" -gt 1 ] && [ "$gated" -eq $((after - 1)) ] || { echo "$wf: a step after the passed lookup isn't skipped ($gated of $((after - 1)))" >&2; fail=1; }
has 'scripts/ci.sh light' "it doesn't run the light checks"
# The title is untrusted: only the job's `if` may read it, never a step.
if sed -n '/^    steps:/,$p' "$wf" | grep -n 'pull_request.title'; then echo "$wf: a step reads the title" >&2; fail=1; fi

# zstd, then the Rust cache (it holds rustup and Zig), then the setup that installs only what is missing.
for w in main pr browser; do
  f=.forgejo/workflows/$w.yml
  line() { grep -nE -- "$1" "$f" | head -1 | cut -d: -f1; }
  zstd=$(line '^ .*apt-get install .*\bzstd\b') cache=$(line 'key: rust-v2-') setup=$(line 'run: scripts/ci-setup\.sh')
  [ -n "$zstd" ] && [ -n "$cache" ] && [ "$zstd" -lt "$cache" ] || { echo "$f: zstd isn't installed before the Rust cache is restored" >&2; fail=1; }
  [ -n "$setup" ] && [ -n "$cache" ] && [ "$setup" -gt "$cache" ] || { echo "$f: ci-setup.sh runs before the Rust cache is restored, so it downloads Zig every time" >&2; fail=1; }
done

# Only a release reaches the browser flows from ci.sh: a PR and a push to main never wait on Playwright.
release=$(sed -n '/^if \[ "$mode" = release \]; then$/,/^fi$/p' scripts/ci.sh)
if [ "$(grep -cE '^[^#]*(ci-browser|playwright)' scripts/ci.sh)" != 1 ] || ! grep -q 'scripts/ci-browser.sh' <<<"$release"; then
  echo "scripts/ci.sh: light or full mode reaches Playwright" >&2; fail=1
fi
# They run on main's schedule instead. Anvil's queue tells such a run by its trigger, so no push may start it.
wf=.forgejo/workflows/browser.yml
has '  schedule:' 'the browser flows have no schedule'
has 'scripts/ci-browser.sh' "it doesn't run the browser flows"
if grep -nE '^  (push|pull_request):' "$wf"; then echo "$wf: a push or a PR starts it" >&2; fail=1; fi

# The whole suite is two passes that split it by one pattern: files side by side, then the workbench specs (memory),
# long-log and phone-board (time) alone. A failure in the first doesn't stop the second. On a stand-in npx.
stub=$(mktemp -d "${TMPDIR:-/tmp}/ci-browser.XXXXXX")
trap 'rm -rf "$stub"' EXIT
printf '#!/bin/sh\necho "$*" >>"%s/calls"\ncase "$*" in *--grep-invert*) exit 1 ;; esac\n' "$stub" >"$stub/npx"
chmod +x "$stub/npx"
if CI=true PATH="$stub:$PATH" scripts/ci-browser.sh >/dev/null 2>&1; then
  echo "scripts/ci-browser.sh: passes with a failed first pass" >&2; fail=1
fi
calls=$(cat "$stub/calls" 2>/dev/null || true)
apart=$(sed -n 's/^playwright test --workers=3 --grep-invert //p' <<<"$calls")
if [ -z "$apart" ] || ! grep -qxF -- "playwright test --workers=1 --grep $apart" <<<"$calls"; then
  echo "scripts/ci-browser.sh: want 3 workers without a pattern's specs, then those with 1, got: $calls" >&2; fail=1
fi
for f in e2e/workbench*.spec.ts e2e/long-log.spec.ts e2e/phone-board.spec.ts; do
  [ -n "$apart" ] && grep -qE -- "$apart" <<<"$f" || { echo "scripts/ci-browser.sh: $f doesn't run alone" >&2; fail=1; }
done

# test-changed runs only changed specs, never the whole suite, and none with --no-e2e. Untracked files count as changed.
probe_spec=e2e/zz-probe.spec.ts probe_shared=crates/server/src/rpc/zz_probe.rs
trap 'rm -rf "$stub" "$probe_spec" "$probe_shared"' EXIT
touch "$probe_shared"
plan=$(scripts/test-changed.sh -n HEAD)
grep -q 'cargo test -q -p anvil-server$' <<<"$plan" || { echo "a shared file: want every server test, got: $plan" >&2; fail=1; }
if grep -q playwright <<<"$plan"; then echo "a shared file ran Playwright: $plan" >&2; fail=1; fi
touch "$probe_spec"
plan=$(scripts/test-changed.sh -n HEAD)
grep -q "npx playwright test $probe_spec" <<<"$plan" || { echo "a changed spec: want it alone, got: $plan" >&2; fail=1; }
if grep -q playwright <<<"$(scripts/test-changed.sh -n --no-e2e HEAD)"; then echo "--no-e2e ran Playwright" >&2; fail=1; fi

# The perf spec runs only on request: CI leaves a changed one out and says so; a local run (the container's too) runs
# it with ANVIL_PERF set.
perf=e2e/perf.spec.ts perf_copy=$(mktemp "${TMPDIR:-/tmp}/perf-spec.XXXXXX")
cp "$perf" "$perf_copy"
trap 'rm -rf "$stub" "$probe_spec" "$probe_shared"; cp "$perf_copy" "$perf"; rm -f "$perf_copy"' EXIT
echo '// probe' >>"$perf"
plan=$(env -u ANVIL_IN_CONTAINER CI=true scripts/test-changed.sh -n HEAD)
if grep -q "perf.spec" <<<"$(grep playwright <<<"$plan")"; then echo "CI ran the perf spec: $plan" >&2; fail=1; fi
grep -q "npx playwright test $probe_spec" <<<"$plan" || { echo "CI dropped the other specs with perf: $plan" >&2; fail=1; }
grep -q 'not run in CI' <<<"$plan" || { echo "CI left perf out without saying so: $plan" >&2; fail=1; }
rm -f "$probe_spec"
plan=$(env -u ANVIL_IN_CONTAINER CI=true scripts/test-changed.sh -n HEAD)
if grep -q 'npx playwright' <<<"$plan"; then echo "CI with only perf changed ran Playwright: $plan" >&2; fail=1; fi
for local_env in "-u CI -u ANVIL_IN_CONTAINER" "CI=true ANVIL_IN_CONTAINER=1"; do
  plan=$(env $local_env scripts/test-changed.sh -n HEAD)
  grep -q "ANVIL_PERF=1 npx playwright test $perf" <<<"$plan" || { echo "local ($local_env): want the perf spec, got: $plan" >&2; fail=1; }
done
exit $fail
