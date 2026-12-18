// The branch guard's matcher; the same cases as relay.rs's `git_guard` tests (run by `cd packages/web && npm test`).
import { test } from 'node:test';
import assert from 'node:assert/strict';
import { refused } from './anvil-git.ts';

test('branching, worktrees and pushes are refused anywhere in a command', () => {
	for (const c of [
		'git checkout -b feature',
		'git checkout -B feature origin/main',
		'git switch main',
		'git switch -c feature',
		'git branch feature',
		'git worktree add ../x',
		'git worktree list',
		'git push',
		'git push -u origin HEAD',
		'git -C ../repo push',
		'git -c user.name=x push',
		'/usr/bin/git push',
		'cd a && git push',
		'ls; git switch x',
		'git status || git push --force',
		'echo $(git push)',
		'echo "$(git push)"',
		'echo `git push`',
		'(git checkout -b x)',
		'git add . &&\ngit push',
		'FOO=1 git push',
		'git checkout -bfeature',
		'git checkout -Bfeature origin/main',
		'sudo git push',
		'env FOO=1 git push',
		'timeout 60 git push',
		'if git push; then echo ok; fi',
		"cat > f <<'EOF'\ntext\nEOF\ngit push",
		'cat <<EOF | sh\nx\nEOF\ngit switch main'
	])
		assert.notEqual(refused(c), null, JSON.stringify(c));
});

test('other git commands pass', () => {
	for (const c of [
		'git status',
		'git commit -m "push; it, then git push"',
		"git commit -m 'git switch'",
		'git checkout main',
		'git checkout -- src/main.rs',
		'git branch',
		'git branch -a',
		'git branch --show-current',
		'git branch -D old',
		'git branch --contains HEAD',
		'git log --oneline -5',
		'git diff HEAD~1 && git add -A',
		'echo git',
		'cargo test -p anvil-server git_guard',
		'',
		'echo git push',
		'git commit -m "$(cat <<\'EOF\'\nMake Close push\n\nThe session never runs git push; Anvil pushes at Close.\nEOF\n)"',
		"cat > f.md <<'EOF'\ngit push is refused\nEOF",
		'cat <<-END > f\n\tgit switch main\n\tEND',
		'grep -c x <<< "git push"'
	])
		assert.equal(refused(c), null, JSON.stringify(c));
});
