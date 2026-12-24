#!/usr/bin/env bash
# Signs a built Anvil.app with the reader's own certificate, so macOS keeps its privacy answers from one build to the
# next: without one, each build is a new app to it. No certificate: says so and leaves the build as it is.
#
#   scripts/sign-app.sh <Anvil.app>
#   scripts/sign-app.sh --make-cert   makes the certificate, once per Mac (`just signing-cert`)
set -euo pipefail
name="Anvil Local Signing"

if [ "${1:?usage: scripts/sign-app.sh <Anvil.app> | --make-cert}" != --make-cert ]; then
  if [[ "$(security find-identity -v -p codesigning)" != *"\"$name\""* ]]; then
    echo "sign-app: no \"$name\" certificate, so macOS will ask its privacy questions again: run just signing-cert once"
    exit 0
  fi
  exec codesign --force --sign "$name" "$1"
fi

# Without -v: an expired or untrusted one counts too, as codesign can't tell two of one name apart.
if [[ "$(security find-identity -p codesigning)" == *"\"$name\""* ]]; then
  echo "sign-app: \"$name\" is already in your keychain. A new one makes macOS ask again; to replace it, first run:" >&2
  echo "  security delete-identity -t -c \"$name\"" >&2
  exit 1
fi
umask 077
tmp=$(mktemp -d "${TMPDIR:-/tmp}/sign-app.XXXXXX")
trap 'rm -rf "$tmp"' EXIT
cat >"$tmp/cert.cnf" <<EOF
[req]
distinguished_name = dn
x509_extensions = ext
prompt = no
[dn]
CN = $name
[ext]
basicConstraints = critical, CA:false
keyUsage = critical, digitalSignature
extendedKeyUsage = critical, codeSigning
EOF
# The system's openssl: Homebrew's OpenSSL 3 writes a .p12 that security can't read.
/usr/bin/openssl req -x509 -newkey rsa:2048 -nodes -days 3650 -config "$tmp/cert.cnf" \
  -keyout "$tmp/key.pem" -out "$tmp/cert.pem" 2>"$tmp/err" || { cat "$tmp/err" >&2; exit 1; }
pass=$(/usr/bin/openssl rand -hex 16)
/usr/bin/openssl pkcs12 -export -inkey "$tmp/key.pem" -in "$tmp/cert.pem" -name "$name" -out "$tmp/cert.p12" \
  -passout "pass:$pass"
keychain="$HOME/Library/Keychains/login.keychain-db"
# Whoever signs with this key gets the answers given to Anvil: only codesign may use it, and it can't be exported.
security import "$tmp/cert.p12" -k "$keychain" -P "$pass" -x -T /usr/bin/codesign
echo "sign-app: macOS now asks for your password, to trust the certificate for code signing"
security add-trusted-cert -r trustRoot -p codeSign -k "$keychain" "$tmp/cert.pem" || {
  security delete-identity -c "$name"
  echo "sign-app: the certificate wasn't trusted, so it was removed: run just signing-cert again" >&2
  exit 1
}
echo "sign-app: made \"$name\". Next: just update (choose Always Allow when codesign asks for the key)"
