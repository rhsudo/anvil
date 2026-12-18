// Plan mode's bash filter (run by `cd packages/web && npm test`; not installed with the extension).
import { test } from 'node:test';
import assert from 'node:assert/strict';
import { readOnly } from './anvil-plan.ts';

test('reading commands pass', () => {
	for (const c of ['ls -la', 'cat src/main.rs', 'grep -rn foo src', 'rg foo', 'find . -name "*.rs"', 'fd main', 'git status', 'git log --oneline -5', 'git diff HEAD~1', 'git branch', 'git branch --show-current', 'git branch -a'])
		assert.equal(readOnly(c), true, c);
});

test('anything that writes, runs or chains is blocked', () => {
	for (const c of [
		'git status\nrm -rf src',
		'git status\r\nnpm install',
		'ls; rm x',
		'cat a > b',
		'echo $(rm x)',
		'git branch -D main',
		'git branch new-branch',
		"sed -n '1w /tmp/x' file",
		'find . -delete',
		'find . -exec rm {} +',
		'fd . -x rm',
		'rg --pre ./run foo',
		'git diff --output=x',
		'git checkout main',
		'npm install',
		''
	])
		assert.equal(readOnly(c), false, JSON.stringify(c));
});
