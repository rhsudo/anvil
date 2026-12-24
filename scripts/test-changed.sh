#!/usr/bin/env bash
# Runs the tests a change touches: the files changed since the merge base with main (or the ref given), committed or
# not. Picks tests by path (a module's test of the same name); shared files (proto, migrations, manifests, the server's
# wiring) run every Rust test. Playwright runs only the specs that changed, never the whole suite: that runs on main
# on a schedule (docs/continuous-integration.md). It can miss a test broken indirectly: main's run catches it.
#
#   scripts/test-changed.sh          plan and run
#   scripts/test-changed.sh -n       plan only
#   scripts/test-changed.sh -n HEAD~1  against another ref
#   scripts/test-changed.sh --no-e2e   no Playwright at all (PR checks)
set -euo pipefail
cd "$(dirname "$0")/.."

args=("$@")
dry= e2e=1
while [ $# -gt 0 ]; do
  case "$1" in
    -n) dry=1 ;;
    --no-e2e) e2e= ;;
    *) break ;;
  esac
  shift
done
# On the Mac, a run goes through CI's container (scripts/in-container.sh); a plan runs nothing and stays here.
[ -n "$dry${ANVIL_IN_CONTAINER:-}${CI:-}" ] || exec scripts/in-container.sh scripts/test-changed.sh ${args[@]+"${args[@]}"}
# Linking every test binary at once runs the container out of memory (rustc killed by SIGKILL), as in scripts/ci.sh.
export CARGO_BUILD_JOBS="${CARGO_BUILD_JOBS:-4}"
base=$(git merge-base HEAD "${1:-main}")
changed=$({ git diff --name-only "$base"; git ls-files --others --exclude-standard; } | sort -u)

core="" server="" server_mods="" specs="" all_core="" all_server="" ui_unit="" design="" workbench=""
add_core() { for t; do [ -f "crates/core/tests/$t.rs" ] && core="$core $t"; done; return 0; }
# The server's tests are modules of one binary (tests/server/), except the few with a binary of their own (tests/*.rs).
add_server() {
  for t; do
    if [ -f "crates/server/tests/server/$t.rs" ]; then server_mods="$server_mods $t"
    elif [ -f "crates/server/tests/$t.rs" ]; then server="$server $t"; fi
  done
  return 0
}
has_server() { [ -f "crates/server/tests/server/$1.rs" ] || [ -f "crates/server/tests/$1.rs" ]; }
add_spec() { for t; do [ -f "e2e/$t.spec.ts" ] && specs="$specs e2e/$t.spec.ts"; done; return 0; }
everything() { all_core=1 all_server=1; }

for f in $changed; do
  name=$(basename "$f"); stem=${name%%.*}
  case "$f" in
    proto/* | crates/server/migrations/* | Cargo.* | crates/*/Cargo.toml | package*.json | packages/web/package*.json \
      | crates/server/src/lib.rs | crates/server/src/rpc/* | crates/server/src/actors.rs \
      | crates/server/src/main.rs | crates/core/src/lib.rs)
      everything ;;
    # A module's tests are named after it, or after its folder and it (core/src/diff/gaps.rs → tests/diff_gaps.rs).
    crates/core/src/*/*.rs)
      dir=${f#crates/core/src/}; dir=${dir%%/*}
      for t in "$stem" "${dir}_$stem"; do add_core "$t"; add_server "$t"; done ;;
    crates/core/src/*.rs) add_core "$stem"; add_server "$stem" ;;
    crates/core/tests/*/* | crates/core/tests/fixtures.rs | tests/fixtures/*) all_core=1 ;;
    crates/core/tests/*.rs) add_core "$stem" ;;
    tests/fake-cli/*) add_server terminals ;;
    crates/server/src/ai/agent/* | tests/fake-pi/*)
      add_server agent guide ai_review briefings ;;
    # Before the flat arms: a case `*` matches `/` too. A module's tests are named after its folder and it, or after it
    # (ai/review.rs → ai_review, local/checks.rs → local_checks before checks, local/terminals.rs → terminals), else
    # after the nearest folder that has some (local/goals/group.rs → goals).
    crates/server/src/*/*)
      rel=${f#crates/server/src/}; rel=${rel%.rs}; found=
      while [ -n "$rel" ] && [ -z "$found" ]; do
        up=${rel%/*}; [ "$up" = "$rel" ] && up=
        for t in "${up##*/}_${rel##*/}" "${rel##*/}"; do
          [ -z "$found" ] && has_server "$t" && found=$t
        done
        rel=$up
      done
      [ -n "$found" ] && add_server "$found" ;;
    crates/server/src/*.rs) add_server "$stem" ;;
    crates/server/kit/*)
      add_server cli_dirs goals
      case "$f" in *.ts) ui_unit=1 ;; esac ;;
    crates/server/tests/server/main.rs) all_server=1 ;;
    crates/server/tests/server/*.rs) add_server "$stem" ;;
    crates/server/tests/*/*) all_server=1 ;;
    crates/server/tests/*.rs) add_server "$stem" ;;
    e2e/*.spec.ts) add_spec "${stem}" ;;
    packages/workbench/*) workbench=1 ;;
    # The design system: its source guards run with the UI unit tests, and its own checks.
    packages/*) ui_unit=1; design=1 ;;
    packages/web/src/*) case "$f" in *.test.ts | packages/web/src/lib/diagrams/* | packages/web/src/lib/illustration/*) ui_unit=1 ;; esac ;;
    *) ;; # docs, scripts, goals: no tests
  esac
done

uniq_words() { tr ' ' '\n' <<<"$1" | sed '/^$/d' | sort -u | tr '\n' ' '; }
args() { for t in $(uniq_words "$1"); do printf -- '--test %s ' "$t"; done; }

run=()
if [ -n "$all_core" ]; then run+=("cargo test -q -p anvil-core")
elif [ -n "$core" ]; then run+=("cargo test -q -p anvil-core $(args "$core")"); fi
if [ -n "$all_server" ]; then run+=("cargo test -q -p anvil-server")
else
  [ -n "$server" ] && run+=("cargo test -q -p anvil-server $(args "$server")")
  # A module's tests by its path prefix (`goals::`); a prefix inside another name (ci:: in base_ci::) runs those too.
  [ -n "$server_mods" ] && run+=("cargo test -q -p anvil-server --test server -- $(for t in $(uniq_words "$server_mods"); do printf '%s:: ' "$t"; done)")
fi
[ -n "$ui_unit" ] && run+=("(cd packages/web && npm run -s test)")
[ -n "$workbench" ] && run+=("(cd packages/workbench && npm run -s check && npm run -s lint && npm test -s)")
[ -n "$design" ] && run+=("(cd packages/design-system && npm run -s check && npm run -s lint)")
perf="" perf_note=""
if [ -n "$e2e" ] && [[ "$specs" == *perf.spec.ts* ]]; then
  # The perf spec runs only on request, never in CI (docs/continuous-integration.md, Performance): CI drops it. A local
  # run (the container's included: it sets ANVIL_IN_CONTAINER) runs a changed perf spec, with ANVIL_PERF set.
  if [ -n "${CI:-}" ] && [ -z "${ANVIL_IN_CONTAINER:-}" ]; then
    specs=$(tr ' ' '\n' <<<"$specs" | grep -v '^e2e/perf\.spec\.ts$' | tr '\n' ' ' || true)
    perf_note="e2e/perf.spec.ts changed: not run in CI (on request only: ANVIL_PERF=1)."
  else perf="ANVIL_PERF=1 "; fi
fi
if [ -n "$e2e" ] && [ -n "${specs// /}" ]; then
  # In the container (scripts/in-container.sh) the browsers live in a volume: install them, a no-op once there. CI's
  # ci-browser.sh installs them itself.
  [ -n "${ANVIL_IN_CONTAINER:-}" ] && run+=("npx playwright install chromium webkit")
  run+=("${perf}npx playwright test $(uniq_words "$specs")"); fi

[ -n "$perf_note" ] && echo "$perf_note"
if [ ${#run[@]} -eq 0 ]; then echo "No tests for these changes."; exit 0; fi
# What a fresh worktree lacks (node_modules, the workbench server), first: a no-op when it's there.
run=("scripts/prepare-worktree.sh" "${run[@]}")
printf 'Changed since %s: %s files. Running:\n' "$(git rev-parse --short "$base")" "$(wc -w <<<"$changed" | tr -d ' ')"
printf '  %s\n' "${run[@]}"
[ -n "$dry" ] && exit 0
for c in "${run[@]}"; do eval "$c"; done
