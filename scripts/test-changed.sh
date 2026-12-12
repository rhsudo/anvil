#!/usr/bin/env bash
# Runs the tests a change touches: the files changed since the merge base with main (or the ref given), committed or
# not. Picks tests by path (a module's test of the same name, a UI file's specs from the table below); shared files
# (proto, migrations, manifests, the server's wiring) run everything. It can miss a test broken indirectly: CI runs the
# full suites on the PR.
#
#   scripts/test-changed.sh          plan and run
#   scripts/test-changed.sh -n       plan only
#   scripts/test-changed.sh -n HEAD~1  against another ref
set -euo pipefail
cd "$(dirname "$0")/.."

dry=
if [ "${1:-}" = -n ]; then dry=1; shift; fi
base=$(git merge-base HEAD "${1:-main}")
changed=$({ git diff --name-only "$base"; git ls-files --others --exclude-standard; } | sort -u)

core="" server="" specs="" all_core="" all_server="" all_e2e="" ui_unit="" design="" workbench=""
add_core() { for t; do [ -f "crates/core/tests/$t.rs" ] && core="$core $t"; done; return 0; }
add_server() { for t; do [ -f "crates/server/tests/$t.rs" ] && server="$server $t"; done; return 0; }
add_spec() { for t; do [ -f "e2e/$t.spec.ts" ] && specs="$specs e2e/$t.spec.ts"; done; return 0; }
everything() { all_core=1 all_server=1 all_e2e=1; }

for f in $changed; do
  name=$(basename "$f"); stem=${name%%.*}
  case "$f" in
    proto/* | crates/server/migrations/* | Cargo.* | crates/*/Cargo.toml | package*.json | ui/package*.json \
      | playwright.config.ts | crates/server/src/lib.rs | crates/server/src/rpc/* | crates/server/src/actors.rs \
      | crates/server/src/main.rs | crates/core/src/lib.rs)
      everything ;;
    # A module's tests are named after it, or after its folder and it (core/src/diff/gaps.rs → tests/diff_gaps.rs).
    crates/core/src/*/*.rs)
      dir=${f#crates/core/src/}; dir=${dir%%/*}
      for t in "$stem" "${dir}_$stem"; do add_core "$t"; add_server "$t"; add_spec "${t//_/-}"; done ;;
    crates/core/src/*.rs) add_core "$stem"; add_server "$stem"; add_spec "${stem//_/-}" ;;
    crates/core/tests/*/* | crates/core/tests/fixtures.rs | tests/fixtures/*) all_core=1 ;;
    crates/core/tests/*.rs) add_core "$stem" ;;
    tests/fake-cli/*) add_server terminals; add_spec terminals ;;
    crates/server/src/ai/agent/* | tests/fake-pi/*)
      add_server agent guide ai_review briefings; add_spec chat guide ai-review briefings ;;
    # Before the flat arms: a case `*` matches `/` too. A module's tests are named after it or after its folder and it
    # (local/terminals.rs → terminals, ai/review.rs → ai_review), else after the nearest folder that has some
    # (local/goals/group.rs → goals).
    crates/server/src/*/*)
      rel=${f#crates/server/src/}; rel=${rel%.rs}; found=
      while [ -n "$rel" ] && [ -z "$found" ]; do
        up=${rel%/*}; [ "$up" = "$rel" ] && up=
        for t in "${rel##*/}" "${up##*/}_${rel##*/}"; do
          [ -z "$found" ] && { [ -f "crates/server/tests/$t.rs" ] || [ -f "e2e/${t//_/-}.spec.ts" ]; } && found=$t
        done
        rel=$up
      done
      [ -n "$found" ] && { add_server "$found"; add_spec "${found//_/-}"; } ;;
    crates/server/src/*.rs) add_server "$stem"; add_spec "${stem//_/-}" ;;
    crates/server/kit/*)
      add_server cli_dirs goals; add_spec goals
      case "$f" in *.ts) ui_unit=1 ;; esac ;;
    crates/server/tests/*/*) all_server=1 ;;
    crates/server/tests/*.rs) add_server "$stem" ;;
    e2e/*.spec.ts) add_spec "${stem}" ;;
    e2e/*) all_e2e=1 ;;
    ui/src/client/*) all_e2e=1 ;;
    packages/workbench/*) workbench=1; add_spec workbench ;;
    packages/*)
      # The design system: its source guards run with the UI unit tests, and its own checks. No e2e: a screen that
      # adopts a component changes ui/ too, and that brings its specs in.
      ui_unit=1; design=1 ;;
    ui/src/*)
      case "$f" in *.test.ts | ui/src/lib/diagrams/* | ui/src/lib/illustration/*) ui_unit=1 ;; esac
      case "$f" in
        *GuideTab* | *PiLog* | */illustration/*) add_spec guide ;;
        *ReviewTab*) add_spec ai-review ;;
        *ChatView* | *chat.svelte* | *WorkspaceChat* | */routes/chat/* | *ModelQueue*) add_spec chat ;;
        *SummaryTab* | */diagrams/*) add_spec summary ;;
        *ThreadView* | *DraftView* | *CommentComposer* | *LineComments* | *comments.svelte* | *ReviewBar*)
          add_spec summary comments ;;
        *ChangesDiff* | *ChangesTab* | *diff.svelte* | *DiffFileHeader* | *DiffLayoutBar* | *FileTree* | *here.ts \
          | *review.svelte* | *QuietChip* | *icons*) add_spec pr quiet local ;;
        *CommitsTab*) add_spec commits ;;
        *ChecksTab* | *tail.ts) add_spec checks ;;
        *MergePanel* | *QuickMerge* | *PrSidebar*) add_spec pr-actions ;;
        *SidePanel*) add_spec pr-actions local terminals ;;
        *BriefingBar*) add_spec briefings ;;
        *queue.svelte* | *QueueRow* | *SnoozeMenu* | *SyncLine* | */routes/queue/*) add_spec queue ;;
        */routes/overview/*) add_spec overview ;;
        *Terminal* | *terminals.svelte*) add_spec terminals ;;
        */routes/local/*) add_spec local terminals ;;
        */routes/pr/*) add_spec pr ;;
        ui/src/routes/+page.svelte) add_spec auth smoke ;;
        *) all_e2e=1 ;; # shared UI: api.ts, ui.ts, the layout, styles
      esac ;;
    *) ;; # docs, scripts, goals: no tests
  esac
done

uniq_words() { tr ' ' '\n' <<<"$1" | sed '/^$/d' | sort -u | tr '\n' ' '; }
args() { for t in $(uniq_words "$1"); do printf -- '--test %s ' "$t"; done; }

run=()
# The workbench server the workbench tests start (CI fetches it too): a new worktree has none.
case " $all_server$all_e2e $server $specs " in
  *1* | *" workbench "* | *workbench.spec.ts*) run+=("scripts/fetch-workbench-server.sh --if-missing") ;;
esac
if [ -n "$all_core" ]; then run+=("cargo test -q -p anvil-core")
elif [ -n "$core" ]; then run+=("cargo test -q -p anvil-core $(args "$core")"); fi
if [ -n "$all_server" ]; then run+=("cargo test -q -p anvil-server")
elif [ -n "$server" ]; then run+=("cargo test -q -p anvil-server $(args "$server")"); fi
[ -n "$ui_unit" ] && run+=("(cd ui && npm run -s test)")
[ -n "$workbench" ] && run+=("(cd packages/workbench && npm run -s check && npm run -s lint && npm test -s)")
[ -n "$design" ] && run+=("(cd packages/design-system && npm run -s check && npm run -s lint)")
if [ -n "$all_e2e" ]; then run+=("npx playwright test")
elif [ -n "$specs" ]; then
  # The perf spec is skipped unless ANVIL_PERF is set (playwright.config.ts); a change to it means run it.
  case "$specs" in *perf.spec.ts*) perf="ANVIL_PERF=1 " ;; *) perf="" ;; esac
  run+=("${perf}npx playwright test $(uniq_words "$specs")"); fi

if [ ${#run[@]} -eq 0 ]; then echo "No tests for these changes."; exit 0; fi
printf 'Changed since %s: %s files. Running:\n' "$(git rev-parse --short "$base")" "$(wc -w <<<"$changed" | tr -d ' ')"
printf '  %s\n' "${run[@]}"
[ -n "$dry" ] && exit 0
for c in "${run[@]}"; do eval "$c"; done
