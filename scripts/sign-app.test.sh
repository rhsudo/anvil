#!/usr/bin/env bash
# Checks scripts/sign-app.sh on stand-ins for security and codesign, and that `just app` and `just update` sign between
# build and open. On a Mac with the certificate it also signs two different apps for real and compares what macOS knows
# them by. Run: bash scripts/sign-app.test.sh
set -euo pipefail
cd "$(dirname "$0")/.."
name="Anvil Local Signing"
fail=0
bad() { echo "FAIL: $*" >&2; fail=1; }
mkdir -p .scratch
tmp=$(mktemp -d "$PWD/.scratch/sign.XXXXXX")
trap 'rm -rf "$tmp"' EXIT
mkdir "$tmp/bin" "$tmp/tmp"

# Each logs its arguments. $tmp/valid and $tmp/any: what find-identity lists with and without -v. import keeps the
# p12 and its passphrase, add-trusted-cert the certificate. $tmp/fail-<command>: that command fails.
cat >"$tmp/bin/security" <<EOF
#!/usr/bin/env bash
echo "security \$*" >>"$tmp/log"
[ ! -e "$tmp/fail-\$1" ] || exit 1
case "\$1" in
  find-identity) case " \$* " in *" -v "*) cat "$tmp/valid" ;; *) cat "$tmp/any" ;; esac ;;
  import)
    cp "\$2" "$tmp/made.p12"
    while [ \$# -gt 0 ]; do [ "\$1" != -P ] || printf %s "\$2" >"$tmp/pass"; shift; done ;;
  add-trusted-cert) cp "\${!#}" "$tmp/made.pem" ;;
esac
EOF
cat >"$tmp/bin/codesign" <<EOF
#!/usr/bin/env bash
echo "codesign \$*" >>"$tmp/log"
[ ! -e "$tmp/fail-codesign" ]
EOF
chmod +x "$tmp/bin/security" "$tmp/bin/codesign"
: >"$tmp/any"
run() { : >"$tmp/log"; TMPDIR="$tmp/tmp" PATH="$tmp/bin:$PATH" scripts/sign-app.sh "$@" >"$tmp/out" 2>&1; }
logged() { grep -qxF -- "$1" "$tmp/log" || { cat "$tmp/log" >&2; bad "$2"; }; }

# No certificate: today's build, one line naming the fix. An identity of another name doesn't count.
echo '  1) AAAA "Somebody Else"' >"$tmp/valid"
run "My.app" || bad "no certificate: want exit 0"
{ [ "$(wc -l <"$tmp/out")" -eq 1 ] && grep -q 'just signing-cert' "$tmp/out"; } ||
  bad "no certificate: want one line naming just signing-cert"
if grep -q '^codesign' "$tmp/log"; then bad "signed without the certificate"; fi

# With it: signed by it; a failed signature fails the build.
echo "  1) BBBB \"$name\"" >"$tmp/valid"
run "My.app" || bad "signing failed"
logged "codesign --force --sign $name My.app" "wrong codesign arguments"
touch "$tmp/fail-codesign"
if run "My.app"; then bad "a codesign failure passed"; fi

# --make-cert: a code-signing certificate for 10 years, its key for codesign only and not extractable, trusted for code
# signing only; no key or passphrase printed or left behind.
run --make-cert || { cat "$tmp/out"; bad "--make-cert failed"; }
import=$(grep '^security import' "$tmp/log" || true)
[ "$(grep -oE -- ' -T [^ ]+' <<<"$import")" = " -T /usr/bin/codesign" ] || bad "the key isn't for codesign alone: $import"
[[ "$import " == *" -x "* ]] || bad "the key is extractable"
[[ "$import " != *" -A "* ]] || bad "the key is open to every program"
grep -q '^security add-trusted-cert -r trustRoot -p codeSign ' "$tmp/log" || bad "want trust for code signing only"
if grep -q '^security add-trusted-cert.* -d ' "$tmp/log"; then bad "trusted for every user"; fi
touch "$tmp/made.pem" "$tmp/made.p12" "$tmp/pass"
cert=$(/usr/bin/openssl x509 -in "$tmp/made.pem" -noout -text || true)
grep -qE "Subject: CN ?= ?$name" <<<"$cert" || bad "wrong certificate name"
grep -q 'Code Signing' <<<"$cert" || bad "the certificate isn't for code signing"
/usr/bin/openssl x509 -in "$tmp/made.pem" -noout -checkend $((3649 * 86400)) >/dev/null ||
  bad "the certificate lasts under 10 years"
/usr/bin/openssl pkcs12 -in "$tmp/made.p12" -passin "file:$tmp/pass" -nodes >"$tmp/plain" 2>/dev/null ||
  bad "the imported file doesn't open"
grep -q 'PRIVATE KEY' "$tmp/plain" || bad "no key was imported"
if [ ! -s "$tmp/pass" ]; then bad "the key was imported without a passphrase"
elif grep -qF -e "$(cat "$tmp/pass")" -e 'PRIVATE KEY' "$tmp/out"; then bad "a key or passphrase was printed"; fi
[ -z "$(ls -A "$tmp/tmp")" ] || bad "the key was left behind"

# Trust refused (the dialog cancelled): the new identity goes, so a second try starts clean.
touch "$tmp/fail-add-trusted-cert"
if run --make-cert; then bad "--make-cert passed without trust"; fi
logged "security delete-identity -c $name" "an untrusted identity was kept"
[ -z "$(ls -A "$tmp/tmp")" ] || bad "a failure left the key behind"
rm "$tmp/fail-add-trusted-cert"

# One exists, valid or not: a second would be a new app to macOS.
echo "  1) BBBB \"$name\" (CSSMERR_TP_CERT_EXPIRED)" >"$tmp/any"
if run --make-cert; then bad "--make-cert made a second certificate"; fi
if grep -q '^security import' "$tmp/log"; then bad "--make-cert imported beside an existing one"; fi

# Both recipes sign after the build, before the running app quits and the new one opens.
signs() {
  local got
  got=$(sed -n "/^$1:/,/^\$/p" justfile | grep -oE 'tauri build|sign-app\.sh "[^"]*/Anvil\.app"|quit app|^ *open ' |
    sed -E 's/^ *//; s/ (".*)?$//' | paste -sd, -)
  [ "$got" = "$2" ] || bad "just $1 runs: $got; want: $2"
}
signs app "tauri build,sign-app.sh,open"
signs update "tauri build,sign-app.sh,quit app,open"

# The real thing: two apps of different code are the same app to macOS.
real="two real builds signed with the certificate have the same designated requirement"
if [ "$(uname)" != Darwin ]; then
  echo "not tested locally (macOS only): $real" >>"${ANVIL_SKIPPED:-/dev/stderr}"
elif [[ "$(security find-identity -v -p codesigning)" != *"\"$name\""* ]]; then
  echo "not tested (no certificate: run just signing-cert): $real" >&2
else
  for i in 1 2; do
    app="$tmp/$i/A.app"
    mkdir -p "$app/Contents/MacOS"
    echo "int main(void) { return $i; }" | cc -x c - -o "$app/Contents/MacOS/a"
    cat >"$app/Contents/Info.plist" <<EOF
<?xml version="1.0" encoding="UTF-8"?>
<plist version="1.0"><dict>
<key>CFBundleIdentifier</key><string>com.rhsudo.anvil</string>
<key>CFBundleExecutable</key><string>a</string>
<key>CFBundlePackageType</key><string>APPL</string>
</dict></plist>
EOF
    scripts/sign-app.sh "$app"
    codesign -d -r- "$app" 2>/dev/null | grep 'designated =>' >"$tmp/$i.req" ||
      bad "build $i has no designated requirement"
  done
  cmp "$tmp/1.req" "$tmp/2.req" || bad "two builds have different designated requirements"
  grep -q 'identifier "com.rhsudo.anvil"' "$tmp/1.req" || bad "the requirement doesn't name com.rhsudo.anvil"
  if grep -q cdhash "$tmp/1.req"; then bad "the requirement is one build's hash"; fi
fi

[ $fail = 0 ] && echo "sign-app: ok"
exit $fail
