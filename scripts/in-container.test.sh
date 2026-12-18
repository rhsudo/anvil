#!/bin/sh
# Checks scripts/in-container.sh: a second run reuses the image and volumes, the container's build leaves the Mac's
# target/ and packages/web/node_modules untouched, and without Docker it fails at once and runs nothing here. Needs Docker and
# act. Run: sh scripts/in-container.test.sh
set -eu
cd "$(dirname "$0")/.."
fail=0
bad() { echo "FAIL: $*" >&2; fail=1; }
mkdir -p .scratch target packages/web/node_modules
out=.scratch/in-container.out
trap 'rm -f e2e/zz-in-container-probe.spec.ts .scratch/stamp .scratch/ran-on-host "$out" target/.mac-probe packages/web/node_modules/.mac-probe' EXIT

# Reuse: the second run builds nothing and finds what the first wrote in a volume.
scripts/in-container.sh sh -c 'touch /root/.cargo/.probe' >"$out" 2>&1 || { cat "$out"; bad "first run failed"; }
image=$(sed -n 's/^in-container: \(anvil-ci:[0-9a-f]*\),.*/\1/p' "$out")
vols=$(docker volume ls -q --filter name=anvil-ci- | sort)
scripts/in-container.sh test -e /root/.cargo/.probe >"$out" 2>&1 || { cat "$out"; bad "the cargo volume was not reused"; }
if grep -q 'building anvil-ci' "$out"; then bad "the second run rebuilt the image"; fi
[ "$(docker images -q "$image" | wc -l | tr -d ' ')" = 1 ] || bad "want one image $image"
[ "$(docker volume ls -q --filter name=anvil-ci- | sort)" = "$vols" ] || bad "the second run made new volumes"

# The macOS-only skips: each listed once, after the command's own output, and a failing command still fails.
skip='not tested locally (macOS only)'
scripts/in-container.sh sh -c "echo '$skip: a' >> \"\$ANVIL_SKIPPED\"; echo '$skip: a' >> \"\$ANVIL_SKIPPED\"; echo body" >"$out" 2>&1 ||
  { cat "$out"; bad "a run with skips failed"; }
[ "$(grep -c "$skip: a\$" "$out")" = 1 ] || { cat "$out"; bad "a skip isn't listed exactly once"; }
[ "$(grep -n 'body$' "$out" | cut -d: -f1)" -lt "$(grep -n "$skip: a\$" "$out" | cut -d: -f1)" ] ||
  bad "the skips aren't listed at the end"
scripts/in-container.sh sh -c "echo '$skip: b' >> \"\$ANVIL_SKIPPED\"; exit 5" >"$out" 2>&1 && bad "a failing command with skips passed"
grep -q "$skip: b\$" "$out" || { cat "$out"; bad "a failing run's skips aren't listed"; }

# Stop: Anvil SIGKILLs the wrapper's process group, which kills act but not dockerd's job container; the wrapper's
# watcher removes it.
perl -MPOSIX -e 'POSIX::setsid(); exec @ARGV' scripts/in-container.sh sleep 600 >"$out" 2>&1 &
pid=$!
name="in-container-$(printf %s "$(pwd -P)" | shasum -a 256 | cut -c1-12)-$pid"
up=
for _ in $(seq 120); do [ -n "$(docker ps -q --filter "name=$name-")" ] && { up=1; break; }; sleep 1; done
[ -n "$up" ] || { cat "$out"; bad "the stopped run's container never started"; }
# Another run whose pid starts with this one's keeps its container.
decoy="act-${name}0-run-decoy"
docker run -d --name "$decoy" "$image" sleep 600 >/dev/null
kill -KILL -- "-$pid"
gone=
for _ in $(seq 15); do [ -z "$(docker ps -aq --filter "name=$name-")" ] && { gone=1; break; }; sleep 1; done
if [ -z "$gone" ]; then
  docker ps -aq --filter "name=$name-" | xargs docker rm -f >/dev/null 2>&1
  bad "Stop left the run's container running"
fi
sleep 2
[ -n "$(docker ps -q --filter "name=^/$decoy\$")" ] || bad "Stop removed another run's container ($decoy)"
docker rm -f "$decoy" >/dev/null 2>&1 || true

# The Mac untouched: the container sees volumes, not the Mac's folders, and writes nothing into them.
touch target/.mac-probe packages/web/node_modules/.mac-probe
sleep 1
touch .scratch/stamp
scripts/in-container.sh sh -c 'test ! -e target/.mac-probe && test ! -e packages/web/node_modules/.mac-probe &&
  cargo build -q -p anvil-core && (cd packages/web && npm ci --no-audit --no-fund --loglevel=error)' >"$out" 2>&1 ||
  { tail -40 "$out"; bad "containerised cargo build and npm ci failed, or saw the Mac's folders"; }
[ -e target/.mac-probe ] && [ -e packages/web/node_modules/.mac-probe ] || bad "a Mac probe file is gone"
changed=$(find target packages/web/node_modules -newer .scratch/stamp ! -name .mac-probe | head -5)
[ -z "$changed" ] || bad "the container wrote into the Mac's folders: $changed"

# Fails fast, with the message, and nothing runs here.
start=$(date +%s)
status=0
DOCKER_HOST=unix:///nonexistent scripts/in-container.sh sh -c 'touch .scratch/ran-on-host' >"$out" 2>&1 || status=$?
[ "$status" = 3 ] || bad "a dead DOCKER_HOST: want exit 3 (no container), got $status"
[ $(($(date +%s) - start)) -lt 10 ] || bad "a dead DOCKER_HOST took 10 s or more"
grep -q 'Docker is not running' "$out" || { cat "$out"; bad "no 'Docker is not running' message"; }
[ ! -e .scratch/ran-on-host ] || bad "the command ran on the host"
status=0
PATH=/usr/bin:/bin scripts/in-container.sh true >"$out" 2>&1 || status=$?
[ "$status" = 3 ] || bad "no docker on PATH: want exit 3, got $status"
grep -q 'is not installed' "$out" || { cat "$out"; bad "no 'is not installed' message"; }

# --prune drops a labelled volume whose worktree is gone, and keeps one whose worktree is here.
gone="anvil-ci-test-gone-$$" here="anvil-ci-test-here-$$"
docker volume create --label "anvil.worktree=$(pwd -P)/.scratch/no-such-worktree" "$gone" >/dev/null
docker volume create --label "anvil.worktree=$(pwd -P)" "$here" >/dev/null
scripts/in-container.sh --prune >"$out" 2>&1 || { cat "$out"; bad "--prune failed"; }
docker volume inspect "$gone" >/dev/null 2>&1 && bad "--prune kept $gone, whose worktree is gone"
docker volume inspect "$here" >/dev/null 2>&1 || bad "--prune removed $here, whose worktree is here"
docker volume rm -f "$gone" "$here" >/dev/null 2>&1 || true

# Playwright: in the container, a plan installs the browsers before a spec, and both start (their deps are in the image).
probe=e2e/zz-in-container-probe.spec.ts
touch "$probe"
plan=$(ANVIL_IN_CONTAINER=1 scripts/test-changed.sh -n HEAD)
rm -f "$probe"
printf '%s\n' "$plan" | grep -A1 'npx playwright install chromium webkit' | grep -q "npx playwright test $probe" ||
  bad "in the container, a spec's plan doesn't install the browsers first: $plan"
scripts/in-container.sh sh -c 'scripts/prepare-worktree.sh >/dev/null && npx playwright install chromium webkit &&
  node -e "const p = require(\"playwright\"); (async () => { for (const t of [p.chromium, p.webkit]) await (await t.launch()).close(); })().catch(e => { console.error(e); process.exit(1); })"' \
  >"$out" 2>&1 || { tail -40 "$out"; bad "chromium or webkit doesn't start in the container"; }

# ci.sh and test-changed.sh, started here, go through the wrapper before running anything.
for c in "scripts/ci.sh light" "scripts/test-changed.sh HEAD"; do
  env -u CI -u ANVIL_IN_CONTAINER DOCKER_HOST=unix:///nonexistent $c >"$out" 2>&1 && bad "$c passed without Docker"
  grep -q '^scripts/in-container.sh:' "$out" || { cat "$out"; bad "$c did not re-run through scripts/in-container.sh"; }
done

[ $fail = 0 ] && echo "in-container: ok"
exit $fail
