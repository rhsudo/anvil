#!/usr/bin/env bash
# Fails when code outside crates/server/src/forge/ and forgejo/ names Forgejo's client, reads its token or builds a client (facts 4 and 6 of the forge interface). Run: scripts/forge-guard.sh
set -uo pipefail
cd "$(dirname "$0")/.."
src=(crates/server/src crates/desktop/src)
outside=(':!crates/server/src/forge/' ':!crates/server/src/forgejo/')
fail=0
# --untracked: a new file counts before it is committed.
if git grep --untracked -nE 'forgejo::|forgejo_api' -- "${src[@]}" "${outside[@]}"; then fail=1; fi
# The settings actor owns the token's file and its old setting, so actors.rs may name them, but never builds a client.
if git grep --untracked -nE 'forgejo_token|StateFile|host::client|Forgejo::with_user_agent' -- "${src[@]}" "${outside[@]}" ':!crates/server/src/actors.rs' ':!crates/server/src/state_file.rs'; then fail=1; fi
if git grep --untracked -nE 'host::client' -- crates/server/src/actors.rs; then fail=1; fi
if [ "$fail" = 1 ]; then
  echo "the lines above use Forgejo outside crates/server/src/forge/: go through the Forge trait (crate::forge), and keep Forgejo's client in forge/ and forgejo/" >&2
fi
exit $fail
