#!/bin/sh
# Checks scripts/in-container.sh: a second run reuses the image and volumes, the container's build leaves the Mac's
# target/ and packages/web/node_modules untouched, and without Docker it fails at once and runs nothing here. The first
# cases run on stand-in commands anywhere; in the container it ends after them, as the rest needs Docker and act.
# Run: sh scripts/in-container.test.sh
set -eu
cd "$(dirname "$0")/.."
fail=0
bad() { echo "FAIL: $*" >&2; fail=1; }
mkdir -p .scratch target packages/web/node_modules
out=.scratch/in-container.out
stub=$(mktemp -d "$PWD/.scratch/stub.XXXXXX")
trap 'rm -rf "$stub"; rm -f e2e/zz-in-container-probe.spec.ts .scratch/stamp .scratch/ran-on-host "$out" target/.mac-probe packages/web/node_modules/.mac-probe' EXIT

# Stand-ins for docker, act, colima and df, first on PATH: each but df logs its call. $stub/gone: a volume of a gone
# worktree exists. $stub/noimage: the image isn't built yet, and a build keeps its ci-setup.sh as $stub/built.
# $stub/unseeded: the cache volume lacks the workbench tarball, and what is piped into it is kept as $stub/seeded. $stub/free: the Mac's free GB, which a trim replaces with $stub/trimmed when that exists.
cat >"$stub/docker" <<EOF
#!/bin/sh
echo "docker \$*" >>"$stub/log"
case "\$1 \$2" in
  "volume ls") [ ! -e "$stub/gone" ] || echo gone-vol ;;
  "volume inspect") echo /nonexistent/worktree ;;
  "image inspect") [ ! -e "$stub/noimage" ] ;;
  "run --rm") [ ! -e "$stub/unseeded" ] ;;
  "run -i") cat >"$stub/seeded" ;;
  "build -q") for ctx; do :; done; cp -p "\$ctx/ci-setup.sh" "$stub/built" ;;
esac
EOF
cat >"$stub/act" <<EOF
#!/bin/sh
echo "act \$*" >>"$stub/log"
if [ -e .actrc ]; then cat .actrc; fi
EOF
cat >"$stub/colima" <<EOF
#!/bin/sh
echo "colima \$*" >>"$stub/log"
if read -r _; then echo "colima read stdin" >>"$stub/log"; fi
[ ! -e "$stub/trimmed" ] || mv "$stub/trimmed" "$stub/free"
EOF
cat >"$stub/df" <<EOF
#!/bin/sh
echo "Filesystem 1024-blocks Used Available Capacity Mounted on"
echo "/dev/disk 971350180 1 \$((\$(cat "$stub/free") * 1048576)) 1% /"
EOF
printf '#!/bin/sh\necho arm64\n' >"$stub/uname"
chmod +x "$stub/uname" "$stub/docker" "$stub/act" "$stub/colima" "$stub/df"
echo 500 >"$stub/free"
# Runs the wrapper on the stand-ins, with input the trim must leave alone.
stubbed() { : >"$stub/log"; echo input | PATH="$stub:/usr/bin:/bin" scripts/in-container.sh "$@" >"$out" 2>&1; }
trims() { grep -c '^colima ssh -- sudo fstrim -v /mnt/lima-colima$' "$stub/log" || true; }

# A removed volume's space goes back to the Mac: one trim, and none when nothing was removed.
touch "$stub/gone"
stubbed --prune || { cat "$out"; bad "--prune with a gone worktree's volume failed"; }
grep -q '^docker volume rm gone-vol$' "$stub/log" || bad "--prune kept a gone worktree's volume"
[ "$(trims)" = 1 ] || { cat "$stub/log"; bad "a removed volume: want one trim"; }
if grep -q 'read stdin' "$stub/log"; then bad "the trim read the caller's input"; fi
rm "$stub/gone"
stubbed --prune || { cat "$out"; bad "--prune with nothing to remove failed"; }
[ "$(trims)" = 0 ] || bad "a trim with no volume removed"
# Another Docker setup, without Colima: one line, and the prune still passes.
touch "$stub/gone"
mv "$stub/colima" "$stub/colima.off"
stubbed --prune || { cat "$out"; bad "--prune without Colima failed"; }
[ "$(grep -vc 'removed gone-vol' "$out")" = 1 ] && grep -q "couldn't trim Docker's disk" "$out" ||
  { cat "$out"; bad "without Colima: want one line on the trim"; }
mv "$stub/colima.off" "$stub/colima"
rm "$stub/gone"

# Too little free space on the Mac: one trim, then exit 3 (no container) before any starts, naming the space and the fix.
starts() { grep -E '^(act|docker (build|run)) ' "$stub/log" || true; }
echo 5 >"$stub/free"
status=0
stubbed true || status=$?
[ "$status" = 3 ] || { cat "$out"; bad "5 GB free: want exit 3, got $status"; }
grep -q 'only 5 GB free on this Mac.*--prune' "$out" || { cat "$out"; bad "5 GB free: the message lacks the space or the fix"; }
[ -z "$(starts)" ] || bad "5 GB free: a container started: $(starts)"
[ "$(trims)" = 1 ] || bad "5 GB free: want one trim before refusing"
if grep -q 'read stdin' "$stub/log"; then bad "the trim before refusing read the caller's input"; fi
stubbed --prune || { cat "$out"; bad "5 GB free: --prune was refused"; }
# A trim that frees enough lets the run go on; so does enough space, with no trim.
echo 60 >"$stub/trimmed"
stubbed true || { cat "$out"; bad "a run whose trim freed enough space failed"; }
starts | grep -q '^act ' || bad "a run whose trim freed enough space never reached act"
[ "$(trims)" = 1 ] || bad "low space: want one trim"
stubbed true || { cat "$out"; bad "a run with 60 GB free failed"; }
starts | grep -q '^act ' || bad "a run with 60 GB free never reached act"
[ "$(trims)" = 0 ] || bad "a trim with 60 GB free"

# A small worktree of its own, whose files a session could have swapped, run as Anvil does: this wrapper's text, with
# $0 in that worktree, and stopped after 60 s: reading a named pipe never ends. $stub/private stands for a file the sandbox hides.
wt="$stub/wt"
echo 'PRIVATE "version": "PRIVATE"' >"$stub/private"
fixture() {
  rm -rf "$wt"
  mkdir -p "$wt/scripts" "$wt/packages/workbench"
  git init -q "$wt"
  for src in scripts/ci-setup.sh package-lock.json packages/workbench/server.json; do cp -p "$src" "$wt/$src"; done
}
swapped() {
  : >"$stub/log"
  ANVIL_BUILD_CACHE="$stub/cache" PATH="$stub:/usr/bin:/bin" perl -e 'alarm 60; exec @ARGV' bash -c "$(cat scripts/in-container.sh)" "$wt/scripts/in-container.sh" true >"$out" 2>&1
}
# refused <what> <reason>: exit 1 (3 would mean no container) with the reason, no container, none of the private text.
refused() {
  status=0
  swapped || status=$?
  [ "$status" = 1 ] || { cat "$out"; bad "$1: want exit 1, got $status"; }
  grep -q "$2" "$out" || { cat "$out"; bad "$1: the message lacks '$2'"; }
  # Looking whether the volume has the tarball is a container too, but gives it nothing.
  [ -z "$(starts | grep -v ' test -f ')" ] || bad "$1: a container started: $(starts)"
  if grep -q PRIVATE "$out"; then bad "$1: the output shows the private file"; fi
}
fixture
touch "$stub/noimage"
swapped || { cat "$out"; bad "a run in an untouched worktree failed"; }
starts | grep -q '^act ' || bad "a run in an untouched worktree never reached act"
cmp -s scripts/ci-setup.sh "$stub/built" && [ -x "$stub/built" ] || bad "the image was built without a runnable ci-setup.sh"
for f in scripts/ci-setup.sh package-lock.json packages/workbench/server.json; do
  fixture
  ln -sf "$stub/private" "$wt/$f"
  refused "$f, a link" "$f: it is a link"
done
fixture
ln -f "$stub/private" "$wt/scripts/ci-setup.sh"
refused "ci-setup.sh, a hard link" "scripts/ci-setup.sh: it is not a regular file with one name"
fixture
rm "$wt/scripts/ci-setup.sh"
mkfifo "$wt/scripts/ci-setup.sh"
refused "ci-setup.sh, a named pipe" "scripts/ci-setup.sh: it is not a regular file with one name"
fixture
mv "$wt/scripts" "$stub/elsewhere"
ln -s "$stub/elsewhere" "$wt/scripts"
refused "scripts/, a link" "scripts: it is a link"
rm "$stub/noimage"

# The workbench tarball reaches the shared volume only as a regular file with the pinned checksum.
fixture
mkdir "$stub/cache"
touch "$stub/unseeded"
tarball="$stub/cache/vscode-reh-linux-arm64-1.0.0-2.tar.gz"
echo workbench >"$stub/good"
echo "PRIVATE, not the pinned tarball" >"$stub/other"
pin() { printf '{\n  "version": "1.0.0",\n  "revision": 2,\n  "linux-arm64": "%s"\n}\n' "$(shasum -a 256 <"$1" | cut -d' ' -f1)" >"$wt/packages/workbench/server.json"; }
pin "$stub/private"
ln -s "$stub/private" "$tarball"
refused "the tarball, a link whose target has the pinned checksum" "1.0.0-2.tar.gz: it is a link"
rm "$tarball"
pin "$stub/good"
cp "$stub/other" "$tarball"
refused "the tarball, wrong checksum" "doesn't match the checksum in packages/workbench/server.json: delete it"
if grep -q "$(shasum -a 256 <"$stub/other" | cut -d' ' -f1)" "$out"; then bad "the output names the checksum found"; fi
[ ! -e "$stub/seeded" ] || bad "a refused tarball reached the volume"
cp "$stub/good" "$tarball"
swapped || { cat "$out"; bad "a run with the pinned tarball failed"; }
cmp -s "$stub/good" "$stub/seeded" || bad "the pinned tarball didn't reach the volume"
# With no tarball on the Mac the run goes on, and with one in the volume already the Mac's isn't even read.
rm "$tarball" "$stub/seeded"
swapped || { cat "$out"; bad "a run with no tarball on the Mac failed"; }
[ ! -e "$stub/seeded" ] || bad "a run with no tarball on the Mac wrote one to the volume"
rm "$stub/unseeded"
cp "$stub/other" "$tarball"
swapped || { cat "$out"; bad "a run whose volume has the tarball read the Mac's"; }
[ ! -e "$stub/seeded" ] || bad "a run whose volume has the tarball copied it again"

# act prints the .actrc of the folder it starts from, so that is never the worktree, which it still binds.
fixture
ln -s "$stub/private" "$wt/.actrc"
swapped || { cat "$out"; bad "a run with an .actrc failed"; }
if grep -q PRIVATE "$out"; then bad "act read the worktree's .actrc"; fi
grep -qF "act workflow_dispatch -C $wt " "$stub/log" || { cat "$stub/log"; bad "act doesn't bind the worktree"; }

# A git dir whose path could add a volume of its own to the workflow: each character that could is refused.
for c in '"' '\' ':' '$' '
'; do
  fixture
  evil="$stub/x${c}y"
  git init -q --bare "$evil"
  rm -rf "$wt/.git"
  ln -s "$evil" "$wt/.git"
  refused "a git dir with '$c' in its path" "refused to bind the git dir"
done

if [ -n "${ANVIL_IN_CONTAINER:-}" ]; then
  echo "not tested locally (macOS only): in-container.sh against a real Docker and act" >>"$ANVIL_SKIPPED"
  [ $fail = 0 ] && echo "in-container: ok (stand-ins)"
  exit $fail
fi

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
