// The branch guard's matcher; the same cases as relay.rs's `git_guard` tests (run by `cd packages/web && npm test`).
import { test } from 'node:test';
import assert from 'node:assert/strict';
import { refused } from './anvil-git.ts';

test('git writes are refused anywhere in a command', () => {
	for (const c of [
		'git checkout -b feature',
		'git checkout -B feature origin/main',
		'git add -A',
		'git commit -m x',
		'git merge origin/main',
		'git pull',
		'git fetch origin',
		'git checkout main',
		'git checkout -- src/main.rs',
		'git restore a.txt',
		'git stash',
		'git mv a b',
		'git rm a',
		'git rebase main',
		'git reset --hard',
		'git revert HEAD',
		'git cherry-pick abc',
		'git branch -D old',
		'git diff HEAD~1 && git add -A',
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
		'git diff > .scratch/fix.patch',
		'git apply -R .scratch/fix.patch',
		'git checkout-index -f -- src/main.rs',
		'git merge-base main HEAD',
		'git show HEAD:a.txt > a.txt',
		'git log --grep "push; it, then git push"',
		"git log --grep 'git switch'",
		'git branch',
		'git branch -a',
		'git branch --show-current',
		'git branch --contains HEAD',
		'git log --oneline -5',
		'echo git',
		'cargo test -p anvil-server git_guard',
		'',
		'echo git push',
		'git log --grep "$(cat <<\'EOF\'\nMake Close push\n\nThe session never runs git push; Anvil pushes at Close.\nEOF\n)"',
		"cat > f.md <<'EOF'\ngit push is refused\nEOF",
		'cat <<-END > f\n\tgit switch main\n\tEND',
		'grep -c x <<< "git push"'
	])
		assert.equal(refused(c), null, JSON.stringify(c));
});

test('refusals_name_the_replacement', () => {
	for (const [c, use] of [
		['git add . && git commit -m x', '`commit` tool'],
		['git merge origin/main', '`merge_main` tool'],
		['git checkout -- a.txt', 'git checkout-index -f -- <file>'],
		['git stash', 'git apply -R .scratch/fix.patch'],
		['git mv a b', '`mv`'],
		['git push', 'Anvil fetches, and pushes']
	]) {
		const why = refused(c) ?? '';
		assert.ok(why.startsWith('Refused: git ') && why.includes(use), `${c}: ${why}`);
	}
});
