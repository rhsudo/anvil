#!/usr/bin/env bash
# Builds Microsoft's MIT Copilot extension from VS Code's source at the commit pinned in packages/workbench/server.json,
# with our patch and cuts and without GitHub's two closed packages, into packages/workbench/copilot/copilot.tar.gz and its
# sha256 (docs/decisions.md, Copilot in the workbench). Run once per VS Code version or change to the patch; commit both.
# Runs in CI's container. Stops when the patch or a cut doesn't fit or a bundled package's licence isn't permissive.
set -euo pipefail
root="$(cd "$(dirname "$0")/.." && pwd)"
[ -n "${ANVIL_IN_CONTAINER:-}" ] || exec "$root/scripts/in-container.sh" scripts/build-copilot.sh
ours="$root/packages/workbench/copilot"
commit="$(node -p 'require(process.argv[1]).vscode.commit' "$root/packages/workbench/server.json")"
work="$(mktemp -d)"
trap 'rm -rf "$work"' EXIT

curl -sSfL "https://codeload.github.com/microsoft/vscode/tar.gz/$commit" -o "$work/vscode.tar.gz"
tar xzf "$work/vscode.tar.gz" -C "$work" "vscode-$commit/extensions/copilot"
src="$work/vscode-$commit/extensions/copilot"
cd "$src"
git apply --check "$ours/anvil.patch" ||
  { echo "packages/workbench/copilot/anvil.patch doesn't fit VS Code $commit: the lines above name what changed" >&2; exit 1; }
git apply "$ours/anvil.patch"
cp "$ours/copilot-api.js" anvil-copilot-api.js

node "$ours/manifest.mjs"
# No install scripts: the build needs none, and they fetch browsers and native modules.
npm ci --ignore-scripts --no-audit --no-fund --loglevel=error
node .esbuild.mts
# The one package the archive holds as it is, not in a bundle.
plugin=node_modules/@vscode/copilot-typescript-server-plugin
node "$ours/licences.mjs" "$src" "$plugin"

out="$work/copilot"
mkdir -p "$out"
# What .vscodeignore ships, without the walkthroughs' pictures.
rm -rf assets/walkthroughs dist/*.map
cp -R --parents package.json package.nls.json LICENSE.txt ThirdPartyNotices.txt assets dist \
  "$plugin" "$out"
# The same source gives the same archive.
tar --sort=name --mtime=@0 --owner=0 --group=0 --numeric-owner -C "$work" -cf - copilot | gzip -9n >"$ours/copilot.tar.gz"
sha256sum "$ours/copilot.tar.gz" | cut -d' ' -f1 >"$ours/copilot.tar.gz.sha256"
echo "built packages/workbench/copilot/copilot.tar.gz ($(wc -c <"$ours/copilot.tar.gz") bytes)"
