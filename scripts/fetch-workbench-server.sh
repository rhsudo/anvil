#!/usr/bin/env bash
# Fetches the workbench server (Code - OSS's reh) pinned in packages/workbench/server.json for this platform: checks
# the pair with monaco-vscode-api, downloads from Forgejo's generic packages, checks the sha256, unpacks into
# target/workbench-server/<version>, and adds Copilot from its archive in the repository (scripts/build-copilot.sh)
# to the server's extensions. `--check-pair` checks only the pair. VSCODE_VERSION overrides the pinned version
# (a mismatched pair must fail). `--if-missing` does nothing, offline, when the pinned server is already unpacked
# (scripts/test-changed.sh plans it before the tests that start it). FORGEJO_TOKEN, when set, authenticates the download.
set -euo pipefail
root="$(cd "$(dirname "$0")/.." && pwd)"
pin="$root/packages/workbench/server.json"
get() { node -p "require(process.argv[1]).$2" "$1"; }

version="${VSCODE_VERSION:-$(get "$pin" vscode.version)}"
commit="$(get "$pin" vscode.commit)"
build="$version-$(get "$pin" revision)"
case "$(uname -s)-$(uname -m)" in
  Darwin-arm64) platform=darwin-arm64 ;;
  Linux-aarch64 | Linux-arm64) platform=linux-arm64 ;;
  *) platform="$(uname -s)-$(uname -m)" ;;
esac
sha="$(get "$pin" "sha256['$platform']")"
dest="$root/target/workbench-server/$version"
copilot="$root/packages/workbench/copilot/copilot.tar.gz"
copilot_sha="$(cat "$copilot.sha256")"
# The sha256 of the tarball and of the Copilot archive $dest came from: a rebuild has the same version and commit. Not in
# the folder the app bundles.
from="$root/target/workbench-server-sha256"
current() {
  [ -n "$sha" ] && [ "$(cat "$from" 2>/dev/null)" = "$sha $copilot_sha" ] &&
    [ "$(get "$dest/product.json" commit 2>/dev/null)" = "$commit" ]
}
if [ "${1:-}" = --if-missing ] && current; then
  echo "already at $dest"
  exit 0
fi
mva="$(get "$root/packages/workbench/package.json" "dependencies['@codingame/monaco-vscode-api']")"
[ "$mva" = "$(get "$pin" monacoVscodeApi)" ] ||
  { echo "monaco-vscode-api $mva in package.json is not $(get "$pin" monacoVscodeApi) in server.json" >&2; exit 1; }
# monaco-vscode-api's own package.json names the VS Code it is built from (not in the published package).
paired="$(curl -sSfL "https://raw.githubusercontent.com/CodinGame/monaco-vscode-api/v$mva/package.json" |
  node -e 'let s="";process.stdin.on("data",d=>s+=d).on("end",()=>{const v=JSON.parse(s).config.vscode;console.log(v.version+" "+v.commit)})')"
[ "$paired" = "$version $commit" ] ||
  { echo "monaco-vscode-api $mva is VS Code $paired; the server is pinned at $version $commit" >&2; exit 1; }
echo "pair ok: monaco-vscode-api $mva = VS Code $version ($commit)"
[ "${1:-}" = --check-pair ] && exit 0

[ -n "$sha" ] && [ "$sha" != undefined ] || { echo "no sha256 pinned for $platform" >&2; exit 1; }
# The app bundles target/workbench-server whole: keep only the pinned version there (its tarball stays in the cache).
prune() { find "$root/target/workbench-server" -mindepth 1 -maxdepth 1 ! -name "$version" -exec rm -rf {} +; }
if current; then
  prune
  echo "already at $dest"
  exit 0
fi

# One download per machine, shared by worktrees; the build script writes the same file.
cache="${ANVIL_BUILD_CACHE:-$HOME/.cache/anvil}"
tarball="$cache/vscode-reh-$platform-$build.tar.gz"
mkdir -p "$cache"
if [ ! -f "$tarball" ] || [ "$(shasum -a 256 "$tarball" | cut -d' ' -f1)" != "$sha" ]; then
  curl -sSfL ${FORGEJO_TOKEN:+-H "Authorization: token $FORGEJO_TOKEN"} -o "$tarball.part" \
    "$(get "$pin" package)/$build/vscode-reh-$platform.tar.gz"
  mv "$tarball.part" "$tarball"
fi
got="$(shasum -a 256 "$tarball" | cut -d' ' -f1)"
[ "$got" = "$sha" ] || { echo "sha256 of $tarball is $got, pinned $sha" >&2; rm -f "$tarball"; exit 1; }

got="$(shasum -a 256 "$copilot" | cut -d' ' -f1)"
[ "$got" = "$copilot_sha" ] || { echo "sha256 of $copilot is $got, pinned $copilot_sha" >&2; exit 1; }

tmp="$(mktemp -d "$root/target/workbench-server.XXXXXX" 2>/dev/null || { mkdir -p "$root/target" && mktemp -d "$root/target/workbench-server.XXXXXX"; })"
tar xzf "$tarball" -C "$tmp"
[ "$(get "$tmp/vscode-reh-$platform/product.json" commit)" = "$commit" ] || { echo "the server's commit is not $commit" >&2; rm -rf "$tmp"; exit 1; }
tar xzf "$copilot" -C "$tmp/vscode-reh-$platform/extensions"
rm -rf "$from" "$dest"
mkdir -p "$(dirname "$dest")"
mv "$tmp/vscode-reh-$platform" "$dest"
echo "$sha $copilot_sha" >"$from"
rmdir "$tmp"
prune
echo "unpacked $dest"
