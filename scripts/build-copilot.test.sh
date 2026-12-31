#!/usr/bin/env bash
# Checks scripts/build-copilot.sh on small stand-in sources: it builds with our patch and without GitHub's packages, and
# stops when the patch doesn't fit or a bundled package's licence is missing or not permissive.
# Run: bash scripts/build-copilot.test.sh
set -euo pipefail
cd "$(dirname "$0")/.."
fail=0
bad() { echo "FAIL: $*" >&2; [ ! -f "$t/out" ] || sed 's/^/  | /' "$t/out" >&2; fail=1; }
t="$(mktemp -d "${TMPDIR:-/tmp}/build-copilot.XXXXXX")"
trap 'rm -rf "$t"' EXIT
wt="$t/wt" ours="$t/wt/packages/workbench/copilot" src="$t/vscode-abc/extensions/copilot"
mkdir -p "$wt/scripts" "$ours" "$t/bin"
cp scripts/build-copilot.sh "$wt/scripts/"
cp packages/workbench/copilot/{licences,manifest}.mjs "$ours/"
echo '{"set": {"publisher": "anvil"}, "cut": {"commands": ["cloud\\..*"], "languageModelTools": ["github"]}, "withModel": ["ask"], "add": {"chatViewsWelcome": [{"title": "Add one"}]}}' >"$ours/manifest.json"
echo 'module.exports = "stand-in";' >"$ours/copilot-api.js"
echo '{"vscode": {"commit": "abc"}}' >"$wt/packages/workbench/server.json"
printf -- '--- a/extension.js\n+++ b/extension.js\n@@ -1 +1 @@\n-publisher = "GitHub";\n+publisher = "anvil";\n' >"$ours/anvil.patch"
# curl gives the stand-in source; npm fails if the lock file still names GitHub's packages.
printf '#!/bin/sh\ntar czf "$4" -C "%s" vscode-abc\n' "$t" >"$t/bin/curl"
printf '#!/bin/sh\n! grep -E "copilot-api|@github/copilot" package.json package-lock.json\n' >"$t/bin/npm"
chmod +x "$t/bin/curl" "$t/bin/npm"

# source <first line of extension.js> <the lock's entry for "runtime"> <licence of "devtool", bundled though only for development> [licence of the copied plugin]
source_tree() {
  rm -rf "$t/vscode-abc" "$ours"/copilot.tar.gz*
  mkdir -p "$src"/{assets,node_modules/{runtime,devtool,unused,@vscode/copilot-typescript-server-plugin}}
  echo "$1" >"$src/extension.js"
  cat >"$src/.esbuild.mts" <<'JS'
import { cpSync, mkdirSync, writeFileSync } from 'node:fs';
mkdirSync('dist/meta', { recursive: true });
cpSync('extension.js', 'dist/extension.js');
writeFileSync('dist/meta/extension.json', JSON.stringify({ inputs: { 'src/a.ts': {}, 'node_modules/devtool/lib/a.js': {} } }));
JS
  touch "$src"/{package.nls.json,LICENSE.txt,assets/icon.png}
  local closed='"@vscode/copilot-api": "1", "@github/copilot": "1", "runtime": "1"'
  cat >"$src/package.json" <<JSON
{"publisher": "GitHub", "dependencies": {$closed}, "contributes": {
 "chatParticipants": [{"id": "ask", "when": "on"}, {"id": "other"}], "chatViewsWelcome": [],
 "commands": [{"command": "explain"}, {"command": "$cloud.open"}], "menus": {"title": [{"command": "explain"}, {"command": "cloud.open"}]},
 "languageModelTools": [{"name": "github", "toolReferenceName": "githubRepo"}, {"name": "read"}],
 "languageModelToolSets": [{"name": "web", "tools": ["fetch", "githubRepo"]}]}}
JSON
  cat >"$src/package-lock.json" <<JSON
{"packages": {"": {"dependencies": {$closed}}, "node_modules/@vscode/copilot-api": {"license": "SEE LICENSE"},
 "node_modules/@github/copilot": {"license": "SEE LICENSE"}, "node_modules/@github/copilot-linux-x64": {"license": "SEE LICENSE"},
 "node_modules/runtime": $2, "node_modules/devtool": {"dev": true, "license": "$3"},
 "node_modules/unused": {"dev": true, "license": "GPL-3.0-only"}}}
JSON
  echo '{"name": "runtime", "version": "1.0.0"}' >"$src/node_modules/runtime/package.json"
  echo '{"name": "devtool", "version": "2.0.0"}' >"$src/node_modules/devtool/package.json"
  echo "{\"name\": \"plugin\", \"version\": \"3.0.0\", \"license\": \"${4:-MIT}\"}" >"$src/node_modules/@vscode/copilot-typescript-server-plugin/package.json"
  echo 'Runtime licence text' >"$src/node_modules/runtime/LICENSE"
}
build() { ANVIL_IN_CONTAINER=1 PATH="$t/bin:$PATH" bash "$wt/scripts/build-copilot.sh" >"$t/out" 2>&1; }
# refused <what> <words its message must have>
refused() {
  if build; then bad "$1: the build passed"; fi
  grep -q "$2" "$t/out" || bad "$1: no message with '$2'"
  [ ! -e "$ours/copilot.tar.gz" ] || bad "$1: an archive was written"
}
cloud=cloud
original='publisher = "GitHub";'

source_tree "$original" '{"license": "MIT"}' "(GPL-3.0-only OR ISC)"
build || bad "a source that fits didn't build"
got="$t/got" && mkdir "$got" && tar xzf "$ours/copilot.tar.gz" -C "$got"
grep -q anvil "$got/copilot/dist/extension.js" || bad "the archive lacks our patch"
want='{"publisher":"anvil","deps":["runtime"],"commands":["explain"],"menu":["explain"],"tools":["read"],"set":["fetch"],"when":["on && github.copilot.hasByokModels",null],"welcome":["Add one"]}'
is="$(node -e 'const p = require(process.argv[1]), c = p.contributes; console.log(JSON.stringify({ publisher: p.publisher,
  deps: Object.keys(p.dependencies), commands: c.commands.map((x) => x.command), menu: c.menus.title.map((x) => x.command),
  tools: c.languageModelTools.map((x) => x.name), set: c.languageModelToolSets[0].tools,
  when: c.chatParticipants.map((x) => x.when ?? null), welcome: c.chatViewsWelcome.map((x) => x.title) }))' "$got/copilot/package.json")"
[ "$is" = "$want" ] || bad "the manifest is $is"
grep -q 'Runtime licence text' "$got/copilot/ThirdPartyNotices.txt" || bad "the archive lacks its packages' licences"
[ ! -e "$got/copilot/dist/meta" ] || bad "the build's own lists are in the archive"
[ "$(cat "$ours/copilot.tar.gz.sha256")" = "$(shasum -a 256 "$ours/copilot.tar.gz" | cut -d' ' -f1)" ] || bad "the sha256 isn't the archive's"

source_tree 'publisher = "Someone";' '{"license": "MIT"}' ISC
refused "a change that no longer fits" "anvil.patch doesn't fit VS Code abc"
cloud=sky
source_tree "$original" '{"license": "MIT"}' ISC
refused "a command to cut that is gone" 'commands cloud.* is not there'
cloud=cloud
source_tree "$original" '{"license": "SEE LICENSE IN LICENSE.md"}' ISC
refused "a licence that isn't permissive" 'runtime@1.0.0: SEE LICENSE IN LICENSE.md'
source_tree "$original" '{}' ISC
refused "a package that names no licence" 'runtime@1.0.0: no licence named'
source_tree "$original" '{"license": "MIT"}' GPL-3.0-only
refused "a development package in the bundle, not permissive" 'devtool@2.0.0: GPL-3.0-only'
source_tree "$original" '{"license": "MIT"}' ISC GPL-3.0-only
refused "a package copied whole, not permissive" 'plugin@3.0.0: GPL-3.0-only'

# The hosts our patch refuses: GitHub's and Microsoft's services the source names, never a model server.
node - packages/workbench/copilot/anvil.patch <<'JS' || bad "the patch's refused hosts"
const [, source] = /^\+\tif \(\/(.+)\/i\.test\(hostname\)/m.exec(require('fs').readFileSync(process.argv[2], 'utf8'));
const refused = new RegExp(source, 'i');
const wrong = [
  ...['api.github.com', 'api.githubcopilot.com', 'raw.githubusercontent.com', 'main.vscode-cdn.net', 'default.exp-tas.com',
    'mobile.events.data.microsoft.com', 'dc.services.visualstudio.com', 'az416426.vo.msecnd.net', 'js.monitor.azure.com',
    'westus-0.in.applicationinsights.azure.com', 'almsearch.dev.azure.com'].filter((host) => !refused.test(host)),
  ...['127.0.0.1', 'api.anthropic.com', 'mine.openai.azure.com', 'mygithub.com'].filter((host) => refused.test(host))
];
if (wrong.length) { console.error(`wrongly refused or let through: ${wrong}`); process.exit(1); }
JS

[ $fail = 0 ] && echo "build-copilot: ok"
exit $fail
