#!/usr/bin/env bash
# Fails if a dropped host or provider name appears in the tree.
# Exempt: planning docs, the donor fixture drop list, lockfiles (registry metadata) and the two scripts that name the words.
set -euo pipefail
cd "$(dirname "$0")/.."
hits=$(git ls-files -z --cached --others --exclude-standard \
  | grep -zvE '^(goals/|AGENTS\.md$|tests/fixtures/DROPPED\.txt$|scripts/(check-banned|copy-fixtures)\.sh$)|(^|/)(package-lock\.json|Cargo\.lock)$' \
  | xargs -0 grep -nIiE 'github|octokit|claude|codex' || true)
if [ -n "$hits" ]; then
  printf '%s\n' "$hits"
  echo "banned identifiers found (see goals/forgejo-rust-port/plan.md, done rule 7)" >&2
  exit 1
fi
echo "no banned identifiers"
