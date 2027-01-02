#!/usr/bin/env bash
# Checks that no commit credits an AI: the hook refuses one (scripts/git-hooks/commit-msg), and a publish stops on one
# (scripts/publish-scan.py, which the public copy leaves out). Run: bash scripts/commit-credit.test.sh
set -euo pipefail
here="$(cd "$(dirname "$0")" && pwd)"
dir="$(mktemp -d)"
trap 'rm -rf "$dir"' EXIT
unset GIT_AUTHOR_NAME GIT_AUTHOR_EMAIL GIT_COMMITTER_NAME GIT_COMMITTER_EMAIL
git init -q -b main "$dir/r" && cd "$dir/r"
git config user.name rhsudo && git config user.email rhsudo@users.noreply.github.com
git config commit.gpgsign false && git config core.hooksPath "$here/git-hooks"
fail() { echo "FAIL: $1" >&2; exit 1; }
commit() { git commit -q --allow-empty "$@" >/dev/null 2>&1; }

commit -m 'Plain' || fail 'a plain commit is refused'
commit -m 'Say why a Co-Authored-By trailer is refused' || fail 'a message about the trailer is refused'
for line in 'Co-Authored-By: Claude <noreply@anthropic.com>' 'Co-authored-by: Claude Opus 5.6 <noreply@anthropic.com>' \
	'  co-authored-by: Some Model <m@example.com>' '🤖 Generated with [Claude Code](https://claude.com/claude-code)'; do
	if commit -m 'Work' -m "$line"; then fail "taken: $line"; fi
done
if commit -m 'Work' --author='Claude <noreply@anthropic.com>'; then fail 'taken: Claude as author'; fi
[ "$(git rev-list --count HEAD)" = 2 ] || fail 'a refused commit is in the history'

if [ -f "$here/publish-scan.py" ]; then
	: >"$dir/private"
	scan() { PUBLISH_HOST=private.invalid PUBLISH_PRIVATE="$dir/private" python3 -I "$here/publish-scan.py" >/dev/null 2>&1; }
	scan || fail 'the scan stops a clean history'
	git config --unset core.hooksPath
	commit -m 'Work' -m 'Co-Authored-By: Claude Opus 5.6 <noreply@anthropic.com>'
	if scan; then fail 'the scan lets a co-author through'; fi
	git reset -q --hard HEAD~1 && git reflog expire --expire=now --all
	commit -m 'Work' --author='Claude <noreply@anthropic.com>'
	if scan; then fail 'the scan lets another author through'; fi
fi
echo 'ok: no commit credits an AI'
