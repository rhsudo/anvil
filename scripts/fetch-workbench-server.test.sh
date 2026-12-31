#!/usr/bin/env bash
# Checks scripts/fetch-workbench-server.sh on a stand-in curl and tarballs: it unpacks the pinned build unchanged, keeps
# it offline while it is the pinned one, and replaces it when only the build's revision and sha256 changed. Copilot's
# archive goes into the server's extensions, is replaced when it alone changed, and is refused when it isn't the pinned one.
# Run: bash scripts/fetch-workbench-server.test.sh
set -euo pipefail
cd "$(dirname "$0")/.."
fail=0
bad() { echo "FAIL: $*" >&2; fail=1; }
t="$(mktemp -d "${TMPDIR:-/tmp}/fetch-workbench.XXXXXX")"
trap 'rm -rf "$t"' EXIT
wt="$t/wt" served="$t/served" server="$t/wt/target/workbench-server/1.0.0"
mkdir -p "$wt/scripts" "$wt/packages/workbench/copilot" "$t/bin"
cp scripts/fetch-workbench-server.sh "$wt/scripts/"
echo '{"dependencies": {"@codingame/monaco-vscode-api": "9.0.0"}}' >"$wt/packages/workbench/package.json"
printf '#!/bin/sh\n[ "$1" = -s ] && echo Linux || echo aarch64\n' >"$t/bin/uname"
# Logs its URL (the last argument); serves the pair, and a package's file from $served.
cat >"$t/bin/curl" <<EOF
#!/usr/bin/env bash
url="\${*: -1}"
echo "\$url" >>"$t/log"
case "\$url" in
  *raw.githubusercontent.com*) echo '{"config": {"vscode": {"version": "1.0.0", "commit": "abc"}}}' ;;
  https://forge/*) while [ "\$1" != -o ]; do shift; done; cp "$served/\${url#https://forge/}" "\$2" ;;
esac
EOF
chmod +x "$t/bin/uname" "$t/bin/curl"
# Copilot's archive in the repository, holding <version>, and its pin.
copilot="$wt/packages/workbench/copilot/copilot.tar.gz"
archive() {
  mkdir -p "$t/copilot" && echo "$1" >"$t/copilot/version"
  tar czf "$copilot" -C "$t" copilot
  shasum -a 256 "$copilot" | cut -d' ' -f1 >"$copilot.sha256"
}
archive 1
# Publishes build 1.0.0-<revision>, which holds a package named as Copilot's, and pins it.
publish() {
  rm -rf "$t/vscode-reh-linux-arm64"
  mkdir -p "$t/vscode-reh-linux-arm64/node_modules/@vscode/copilot-api" "$t/vscode-reh-linux-arm64/extensions/git" "$served/1.0.0-$1"
  echo '{"commit": "abc"}' >"$t/vscode-reh-linux-arm64/product.json"
  echo "$1" >"$t/vscode-reh-linux-arm64/revision"
  tar czf "$served/1.0.0-$1/vscode-reh-linux-arm64.tar.gz" -C "$t" vscode-reh-linux-arm64
  pin "$1" "$(shasum -a 256 "$served/1.0.0-$1/vscode-reh-linux-arm64.tar.gz" | cut -d' ' -f1)"
}
pin() {
  echo "{\"vscode\": {\"version\": \"1.0.0\", \"commit\": \"abc\"}, \"revision\": $1, \"monacoVscodeApi\": \"9.0.0\",
    \"package\": \"https://forge\", \"sha256\": {\"linux-arm64\": \"$2\"}}" >"$wt/packages/workbench/server.json"
}
fetch() { : >"$t/log"; ANVIL_BUILD_CACHE="$t/cache" PATH="$t/bin:$PATH" "$wt/scripts/fetch-workbench-server.sh" "$@" >"$t/out" 2>&1; }

publish 1
fetch --if-missing || { cat "$t/out"; bad "the first fetch failed"; }
grep -qx 'https://forge/1.0.0-1/vscode-reh-linux-arm64.tar.gz' "$t/log" || bad "the download's path lacks the revision"
[ -f "$t/cache/vscode-reh-linux-arm64-1.0.0-1.tar.gz" ] || bad "the cached tarball's name lacks the revision"
diff -r "$t/copilot" "$server/extensions/copilot" || bad "the unpacked server lacks Copilot"
[ "$(diff -rq "$t/vscode-reh-linux-arm64" "$server")" = "Only in $server/extensions: copilot" ] || bad "the unpacked server is not what was published"
[ "$(ls "$wt/target/workbench-server")" = 1.0.0 ] || bad "the folder the app bundles holds more than the server"
fetch --if-missing || { cat "$t/out"; bad "--if-missing failed with the pinned server there"; }
[ ! -s "$t/log" ] || bad "--if-missing went online with the pinned server there: $(cat "$t/log")"

# The same VS Code version and commit, built again.
for flag in --if-missing ""; do
  publish 1 && fetch || bad "back to revision 1 failed"
  publish 2
  fetch $flag || { cat "$t/out"; bad "fetching revision 2 failed ($flag)"; }
  [ "$(cat "$server/revision")" = 2 ] || bad "the old build stayed in target/ (${flag:-no flag})"
done
# Copilot built again, the server as it was: replaced without a download.
archive 2
fetch --if-missing || { cat "$t/out"; bad "fetching with a new Copilot failed"; }
[ "$(cat "$server/extensions/copilot/version")" = 2 ] || bad "the old Copilot stayed in the server"
! grep -q forge "$t/log" || bad "a new Copilot downloaded the server again"
# An archive that isn't the pinned one: refused, and the server stays.
cp "$copilot" "$t/good" && echo more >>"$copilot" && rm "$wt/target/workbench-server-sha256"
if fetch --if-missing; then bad "passed with an archive that isn't the pinned one"; fi
grep -q "sha256 of $copilot is" "$t/out" || { cat "$t/out"; bad "no message for a wrong archive"; }
[ -f "$server/product.json" ] || bad "a wrong archive removed the server"
cp "$t/good" "$copilot" && fetch --if-missing || bad "the pinned archive is refused"
# One unpacked before the sha256 was recorded.
rm "$wt/target/workbench-server-sha256" && echo old >"$server/revision"
fetch --if-missing || { cat "$t/out"; bad "replacing an unrecorded server failed"; }
[ "$(cat "$server/revision")" = 2 ] || bad "a server from an unknown tarball counts as the pinned one"
# Not built yet: refused, never the old one.
pin 3 ""
if fetch --if-missing; then bad "passed with no sha256 pinned"; fi
grep -q 'no sha256 pinned for linux-arm64' "$t/out" || { cat "$t/out"; bad "no 'no sha256 pinned' message"; }

[ $fail = 0 ] && echo "fetch-workbench-server: ok"
exit $fail
