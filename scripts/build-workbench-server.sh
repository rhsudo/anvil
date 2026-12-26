#!/usr/bin/env bash
# Builds Code-OSS's server (reh) at the version pinned in packages/workbench/server.json, uploads it to Forgejo's
# generic packages and prints its sha256 for server.json. Run on the Mac once per version or revision (docs/decisions.md,
# Workbench server): `just workbench-server-build darwin-arm64`, then `linux-arm64` (in Docker).
# Needs FORGEJO_TOKEN (packages: write). About 40–60 minutes per platform.
set -euo pipefail
platform="${1:?platform: darwin-arm64 or linux-arm64}"
root="$(cd "$(dirname "$0")/.." && pwd)"
pin="${PIN:-$root/packages/workbench/server.json}"
version="$(jq -r .vscode.version "$pin")"
commit="$(jq -r .vscode.commit "$pin")"
package="$(jq -r .package "$pin")"
# The same VS Code built again gets its own name: caches and the package keep the old file under the old one.
build="$version-$(jq -r .revision "$pin")"
cache="${ANVIL_BUILD_CACHE:-$HOME/.cache/anvil}"
out="$cache/vscode-reh-$platform-$build.tar.gz"
mkdir -p "$cache"

if [ "${INSIDE_BUILD:-}" != 1 ]; then
  : "${FORGEJO_TOKEN:?FORGEJO_TOKEN with packages: write}"
  case "$platform" in
    linux-*)
      # A named volume for the checkout: a bind mount from macOS makes npm ci crawl. Bookworm, as CI's container, so the
      # server's native modules match its glibc; clang because gcc 12 cannot compile Electron 43's V8 headers.
      docker run --rm --platform "linux/${platform#linux-}" \
        -v anvil-vscode-build:/build -v "$root/scripts:/scripts:ro" -v "$root/packages/workbench:/pin:ro" \
        -v "$cache:/out" -e INSIDE_BUILD=1 -e ANVIL_BUILD_CACHE=/build -e PIN=/pin/server.json -e OUT=/out -e CC=clang-16 -e CXX=clang++-16 \
        "node:$(curl -sSf "https://raw.githubusercontent.com/microsoft/vscode/$version/.nvmrc")-bookworm" \
        bash -c 'apt-get update -qq && apt-get install -y -qq clang-16 jq python3 make g++ pkg-config libkrb5-dev libx11-dev libxkbfile-dev libsecret-1-dev >/dev/null && /scripts/build-workbench-server.sh '"$platform"
      ;;
    darwin-*) INSIDE_BUILD=1 OUT="$cache" "$0" "$platform" ;;
    *) echo "unknown platform $platform" >&2; exit 1 ;;
  esac
  sum="$(shasum -a 256 "$out" | cut -d' ' -f1)"
  curl -sSf -X PUT -H "Authorization: token $FORGEJO_TOKEN" \
    --upload-file "$out" "$package/$build/vscode-reh-$platform.tar.gz"
  echo "uploaded $package/$build/vscode-reh-$platform.tar.gz"
  echo "\"$platform\": \"$sum\""
  exit 0
fi

# Inside the build (the Mac itself, or the Linux container).
src="$cache/vscode-$version"
if [ ! -d "$src/.git" ]; then
  git clone --depth 1 --branch "$version" https://github.com/microsoft/vscode.git "$src"
fi
cd "$src"
[ "$(git rev-parse HEAD)" = "$commit" ] || { echo "tag $version is not commit $commit" >&2; exit 1; }
want="v$(cat .nvmrc)"
if [ "$(node --version)" != "$want" ]; then
  # The Mac: VS Code's own Node, kept in the cache.
  nodedir="$cache/node-$want"
  if [ ! -x "$nodedir/bin/node" ]; then
    mkdir -p "$nodedir"
    curl -sSfL "https://nodejs.org/dist/$want/node-$want-$platform.tar.gz" | tar xz --strip-components=1 -C "$nodedir"
  fi
  export PATH="$nodedir/bin:$PATH"
fi
[ -d node_modules ] || npm ci
# Copilot is dropped below, and a local build has no Copilot SDK: skip its ripgrep shim instead of failing on it.
git checkout -- build/lib/copilot.ts
perl -0pi -e 's/(if \(!fs\.existsSync\(copilotSdkBase\)\) \{\n)/$1\t\treturn;\n/' build/lib/copilot.ts
grep -A1 'existsSync(copilotSdkBase)) {' build/lib/copilot.ts | grep -q return || { echo "the copilot patch no longer applies" >&2; exit 1; }
npm run gulp "vscode-reh-$platform-min"
reh="$(dirname "$src")/vscode-reh-$platform"
# Built-ins Anvil does not use, as Chase drops them (scripts/fetch-vscode-server.ts): AI, Microsoft sign-in, tasks.
for ext in copilot mermaid-markdown-features microsoft-authentication php-language-features simple-browser grunt gulp \
  jake tunnel-forwarding; do
  rm -rf "$reh/extensions/$ext"
done
# Their packages too: GitHub's terms forbid shipping copilot-api with an app (docs/decisions.md, Workbench server).
rm -rf "$reh/node_modules/@vscode/copilot-api" "$reh/node_modules/@github/copilot"*
left="$(find "$reh" -path '*/@vscode/copilot-api' -prune -print -o -path '*/@github/copilot*' -prune -print)"
[ -z "$left" ] || { printf 'Copilot packages are still in the server:\n%s\n' "$left" >&2; exit 1; }
# Extensions come from Open VSX (Code-OSS ships no gallery).
jq '.extensionsGallery = {serviceUrl: "https://open-vsx.org/vscode/gallery", itemUrl: "https://open-vsx.org/vscode/item", resourceUrlTemplate: "https://open-vsx.org/vscode/unpkg/{publisher}/{name}/{version}/{path}"}' \
  "$reh/product.json" >"$reh/product.json.new" && mv "$reh/product.json.new" "$reh/product.json"
tar czf "${OUT:-$cache}/vscode-reh-$platform-$build.tar.gz" -C "$(dirname "$reh")" "vscode-reh-$platform"
# The source (about 7 GB with its node_modules) and the unpacked server are needed only for this build: the tarball
# is all that's kept. The next version bump clones again.
cd /
rm -rf "$src" "$reh"
