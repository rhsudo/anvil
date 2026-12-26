#!/usr/bin/env bash
# Runs a command in CI's container through act, never on this Mac: no test may reach the reader's Claude Code or
# credentials. The image (node:24-bookworm plus scripts/ci-setup.sh full) is tagged by that script's hash and built
# once. Only the worktree is bound (and its git dir, read-only); caches, the Linux target/ and each package's
# node_modules live in named volumes over the Mac's own, which scripts/prepare-worktree.sh fills before every command
# (a no-op once they're ready). Usage: scripts/in-container.sh <command…>
set -euo pipefail
me=scripts/in-container.sh
# Exit 3: no container (act exits 1 for any failed job), so Anvil tells a dead Docker from a failed test.
die() { echo "$me: $1: tests run only in CI's container, never on this Mac" >&2; exit 3; }
command -v docker >/dev/null || die "docker is not installed: brew install docker colima"
command -v act >/dev/null || die "act is not installed: brew install act"
docker info >/dev/null 2>&1 || die "Docker is not running: start it (colima start)"
[ $# -gt 0 ] || { echo "usage: $me <command…> | --prune" >&2; exit 2; }
# Colima's disk is a sparse file on the Mac that keeps a removed volume's blocks until the VM trims it.
trim() {
  colima ssh -- sudo fstrim -v /mnt/lima-colima </dev/null 2>/dev/null ||
    echo "in-container: couldn't trim Docker's disk (only Colima's can be): freed space may not return to the Mac" >&2
}
# Drops the per-worktree volumes whose worktree is gone (each is labelled with its worktree's path). Every run does
# it first: a removed worktree's target volume holds several GB, and Docker's disk filled up on 2026-12-19.
prune() {
  local v p removed=
  for v in $(docker volume ls -q --filter label=anvil.worktree); do
    p="$(docker volume inspect -f '{{index .Labels "anvil.worktree"}}' "$v")"
    [ -d "$p" ] && continue
    if docker volume rm "$v" >/dev/null; then
      echo "in-container: removed $v ($p is gone)"
      removed=1
    else
      echo "in-container: $v is in use, kept" >&2
    fi
  done
  [ -z "$removed" ] || trim
}
if [ "$1" = --prune ]; then
  prune
  exit 0
fi
prune
# A full Mac disk fails a run halfway with a "disk I/O error" and stops every session: refuse first. One worktree's
# volumes take up to 19 GB. An earlier trim may have failed, so trim once before refusing.
min_gb=20
free_gb() { df -Pk "$HOME" | awk 'NR == 2 { print int($4 / 1048576) }'; }
[ "$(free_gb)" -ge $min_gb ] || trim
free="$(free_gb)"
[ "$free" -ge $min_gb ] ||
  die "only $free GB free on this Mac, a run needs $min_gb GB: delete files, or remove finished worktrees and run $me --prune"

cd "$(dirname "$0")/.."
root="$(pwd -P)"
tmp="$(mktemp -d "${TMPDIR:-/tmp}/in-container.XXXXXX")"
trap 'rm -rf "$tmp"' EXIT
# A session can write the worktree and the build cache, and swap a file there for a link to one its sandbox hides, at
# any moment. So each file is opened once, never through a link, and only the copy in $tmp is checked and used.
# take <folder> <path in it>
take() {
  perl -MFcntl -MFile::Copy -e '
    my ($path, $rel, $to) = @ARGV;
    for (split m{/}, $rel) { $path .= "/$_"; -l $path and die "$path: it is a link\n" }
    sysopen(my $in, $path, O_RDONLY | O_NOFOLLOW | O_NONBLOCK) or die "$path: $!\n";
    my @s = stat $in;
    -f _ && $s[3] == 1 or die "$path: it is not a regular file with one name\n";
    copy($in, $to) && chmod($s[2] & 0777, $to) or die "$path: could not copy it: $!\n";
  ' "$1" "$2" "$tmp/${2##*/}" || { echo "$me: refused to copy $2 into the container" >&2; exit 1; }
}
take "$root" scripts/ci-setup.sh
take "$root" package-lock.json
take "$root" packages/workbench/server.json
# Playwright's system deps for the lockfile's version are baked in (its browsers live in a volume). The base image's
# empty ~/.ssh goes too: nothing in the container looks like a home with credentials.
pw="$(grep -A1 '"node_modules/playwright": {' "$tmp/package-lock.json" | sed -n 's/.*"version": "\(.*\)".*/\1/p')"
[ -n "$pw" ] || { echo "$me: no playwright version in package-lock.json" >&2; exit 1; }
dockerfile="FROM node:24-bookworm
COPY ci-setup.sh /tmp/
RUN /tmp/ci-setup.sh full && npx -y playwright@$pw install-deps chromium webkit && rm -rf /tmp/ci-setup.sh /root/.ssh /root/.npm
ENV PATH=/root/.cargo/bin/zig-0.15.2:/root/.cargo/bin:\$PATH"
# Tagged by the setup script and this Dockerfile: a change to either builds a new image.
hash="$({ cat "$tmp/ci-setup.sh"; echo "$dockerfile"; } | shasum -a 256 | cut -c1-12)"
image="anvil-ci:$hash"

if ! docker image inspect "$image" >/dev/null 2>&1; then
  echo "in-container: building $image"
  echo "$dockerfile" | docker build -q -t "$image" -f - "$tmp" >/dev/null
fi

wt="$(printf %s "$root" | shasum -a 256 | cut -c1-12)"
vols=(
  "anvil-ci-cargo:/root/.cargo"
  "anvil-ci-rustup:/root/.rustup"
  "anvil-ci-npm:/root/.npm"
  "anvil-ci-playwright:/root/.cache/ms-playwright"
  "anvil-ci-build-cache:/root/.cache/anvil"
  "anvil-ci-$wt-target:$root/target"
  "anvil-ci-$wt-nm-root:$root/node_modules"
  "anvil-ci-$wt-nm-web:$root/packages/web/node_modules"
  "anvil-ci-$wt-nm-ds:$root/packages/design-system/node_modules"
  "anvil-ci-$wt-nm-wb:$root/packages/workbench/node_modules"
)
for v in "${vols[@]}"; do
  case "$v" in anvil-ci-"$wt"-*)
    n="${v%%:*}"
    docker volume inspect "$n" >/dev/null 2>&1 || docker volume create --label "anvil.worktree=$root" "$n" >/dev/null ;;
  esac
done
# A worktree's .git points into the main checkout's git dir: bound read-only so git works, with no home credentials.
git_dir="$(cd "$(git rev-parse --git-common-dir)" && pwd -P)"
# The path is the session's to choose and goes into the workflow's YAML, where these characters could add a volume.
case "$git_dir" in *[\"\\:\$$'\n']*) echo "$me: refused to bind the git dir: its path has a quote, \\, :, \$ or newline" >&2; exit 1 ;; esac
case "$git_dir/" in "$root"/*) ;; *) vols+=("$git_dir:$git_dir:ro") ;; esac

# The workbench server is a Forgejo package that needs a token: seed the cache volume from the Mac's pinned tarball
# instead, through stdin (no host path mounted, no token passed), once its copy matches the pinned checksum.
version="$(sed -n 's/.*"version": *"\([^"]*\)".*/\1/p' "$tmp/server.json" | head -1)"
revision="$(sed -n 's/.*"revision": *\([0-9]*\).*/\1/p' "$tmp/server.json" | head -1)"
reh="vscode-reh-linux-arm64-$version-$revision.tar.gz"
cache="${ANVIL_BUILD_CACHE:-$HOME/.cache/anvil}"
if [ "$(uname -m)" = arm64 ] && [ -f "$cache/$reh" ] &&
  ! docker run --rm -v anvil-ci-build-cache:/c "$image" test -f "/c/$reh"; then
  take "$cache" "$reh"
  sum="$(sed -n 's/.*"linux-arm64": *"\([^"]*\)".*/\1/p' "$tmp/server.json" | head -1)"
  # The checksum found is never printed: it would tell a session about a file it can't read.
  [ "$(shasum -a 256 <"$tmp/${reh##*/}" | cut -d' ' -f1)" = "$sum" ] ||
    { echo "$me: $cache/$reh doesn't match the checksum in packages/workbench/server.json: delete it" >&2; exit 1; }
  docker run -i --rm -v anvil-ci-build-cache:/c "$image" sh -c "cat > /c/$reh.part && mv /c/$reh.part /c/$reh" <"$tmp/${reh##*/}"
fi

# Unique name: act removes any container named after the same workflow and job, so two runs would kill each other.
wf="$tmp/run.yml"
{
  echo "name: in-container-$wt-$$"
  echo "on:"
  echo "  workflow_dispatch:"
  echo "    inputs:"
  echo "      command: {required: true}"
  echo "jobs:"
  echo "  run:"
  echo "    runs-on: self-hosted"
  echo "    container:"
  echo "      image: $image"
  echo "      volumes:"
  for v in "${vols[@]}"; do printf '        - "%s"\n' "$v"; done
  echo "    env:"
  echo '      ANVIL_IN_CONTAINER: "1"'
  echo '      ANVIL_SKIPPED: /tmp/anvil-macos-only'
  echo '      ANVIL_COMMAND: ${{ inputs.command }}'
  echo "    steps:"
  echo "      - shell: bash"
  echo "        run: |"
  echo "          git config --global --add safe.directory '*'"
  echo "          scripts/ci-setup.sh full"
  # A fresh worktree's volumes are empty: anvil-app's build needs the workbench server. A failure shows; the command runs.
  echo '          scripts/prepare-worktree.sh || echo "in-container: scripts/prepare-worktree.sh failed; the command runs anyway"'
  # The checks only macOS can make, each listed once at the end; the command's own status stays the run's.
  echo '          rc=0; eval "$ANVIL_COMMAND" || rc=$?'
  echo '          [ -s "$ANVIL_SKIPPED" ] && sort -u "$ANVIL_SKIPPED"'
  echo '          exit $rc'
} >"$wf"

echo "in-container: $image, target in volume anvil-ci-$wt-target"
# Anvil's Stop SIGKILLs this script's process group, act with it, but dockerd runs the job container: a watcher in its
# own session (outside that group, holding no pipe) removes this run's container once this script is gone. On a normal
# end act has removed it already. act names it `act-<workflow>-<job>…`: the trailing `-` keeps pid 123 off pid 1234's.
perl -MPOSIX -e 'POSIX::setsid(); exec @ARGV' sh -c 'while kill -0 "$1" 2>/dev/null; do sleep 1; done
  docker ps -aq --filter "name=$2" | xargs docker rm -f >/dev/null 2>&1' watcher "$$" "in-container-$wt-$$-" \
  </dev/null >/dev/null 2>&1 &
# act prints lines of the .actrc in the folder it starts from, through a link too: never start it in the worktree.
cd "$tmp"
act workflow_dispatch -C "$root" -W "$wf" --input command="$(printf '%q ' "$@")" \
  -P "self-hosted=$image" -b --pull=false --rm --container-daemon-socket - --container-options-policy allow \
  --no-cache-server -s GITHUB_TOKEN=unused \
  --env-file /dev/null --secret-file /dev/null --var-file /dev/null --input-file /dev/null
