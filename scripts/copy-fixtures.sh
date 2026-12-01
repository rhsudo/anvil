#!/usr/bin/env bash
# One-shot copy of the donor's test fixtures into tests/fixtures.
# Files whose path or content mentions github, claude or codex are dropped with those features.
# Usage: scripts/copy-fixtures.sh [donor-repo]   (default /Users/me/workspace/gnosis)
set -euo pipefail
donor="${1:-/Users/me/workspace/gnosis}/tests/fixtures"
dest="$(cd "$(dirname "$0")/.." && pwd)/tests/fixtures"
banned='github|claude|codex'

[ -d "$donor" ] || { echo "no fixtures at $donor" >&2; exit 1; }
[ -e "$dest" ] && { echo "$dest exists; fixtures are frozen, not refreshed" >&2; exit 1; }
mkdir -p "$dest"

dropped=0
while IFS= read -r -d '' f; do
  rel="${f#"$donor"/}"
  if printf '%s' "$rel" | grep -qiE "$banned" || grep -qiE "$banned" "$f"; then
    printf '%s\n' "$rel" >> "$dest/DROPPED.txt.tmp"
    dropped=$((dropped + 1))
  else
    mkdir -p "$dest/$(dirname "$rel")"
    cp -p "$f" "$dest/$rel"
  fi
done < <(find "$donor" -type f -print0)

{ echo "# Donor fixtures not copied: they mention github, claude or codex (dropped features)."
  sort "$dest/DROPPED.txt.tmp"; } > "$dest/DROPPED.txt"
rm "$dest/DROPPED.txt.tmp"
(cd "$dest" && find . -type f ! -name MANIFEST.sha256 ! -name DROPPED.txt | sed 's#^\./##' | LC_ALL=C sort | while IFS= read -r p; do shasum -a 256 "$p"; done > MANIFEST.sha256)
echo "copied $(wc -l < "$dest/MANIFEST.sha256" | tr -d ' '), dropped $dropped"
