#!/usr/bin/env bash
# Checks the PR workflow (a WIP PR runs nothing; taking WIP: off runs everything but Playwright) and what
# scripts/test-changed.sh plans. Run: bash scripts/pr-workflow.test.sh
set -euo pipefail
cd "$(dirname "$0")/.."
fail=0
wf=.forgejo/workflows/pr.yml
has() { grep -qF -- "$1" "$wf" || { echo "$wf: $2" >&2; fail=1; }; }
has 'types: [opened, synchronize, reopened, edited]' 'taking WIP: off the title starts no run'
has "    if: \${{ !startsWith(github.event.pull_request.title, 'WIP:') && !startsWith(github.event.pull_request.title, '[WIP]') }}" 'a WIP PR runs its job'
# A commit checked once isn't checked again (a ready PR's description edit): every step after the lookup waits on it.
has 'key: ci-passed-light-${{ github.event.pull_request.head.sha }}' 'no passed marker'
# The cache action puts the compression in an entry's version, so the lookup needs zstd as the save has it.
sed '/id: passed/,$d' "$wf" | grep -qE '^      - run: .*apt-get install .*\bzstd\b' || { echo "$wf: the passed lookup runs before zstd is installed, so it never finds the marker" >&2; fail=1; }
after=$(sed -n '/id: passed/,$p' "$wf" | grep -cE '^      - ')
gated=$(sed -n '/id: passed/,$p' "$wf" | grep -c "^      - if: steps.passed.outputs.cache-hit != 'true'")
[ "$gated" -gt 1 ] && [ "$gated" -eq $((after - 1)) ] || { echo "$wf: a step after the passed lookup isn't skipped ($gated of $((after - 1)))" >&2; fail=1; }
has 'scripts/ci.sh light' "it doesn't run the light checks"
# The title is untrusted: only the job's `if` may read it, never a step.
if sed -n '/^    steps:/,$p' "$wf" | grep -n 'pull_request.title'; then echo "$wf: a step reads the title" >&2; fail=1; fi

# Light exits before the browser flows.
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

# The perf spec runs only on request: CI leaves a changed one out and says so; a local run (the container's too) runs
# it with ANVIL_PERF set.
perf=e2e/perf.spec.ts perf_copy=$(mktemp "${TMPDIR:-/tmp}/perf-spec.XXXXXX")
cp "$perf" "$perf_copy"
trap 'rm -f "$probe_spec" "$probe_shared"; cp "$perf_copy" "$perf"; rm -f "$perf_copy"' EXIT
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
