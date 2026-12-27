import assert from 'node:assert/strict';
import { test } from 'node:test';
import { prKey } from './pr.ts';

void test('two Local PRs with one number, in folders of the same name, are two pull requests', () => {
	const pr = (path: string) => ({ url: `local:${path}#1`, repo: 'app', number: 1 });
	assert.notEqual(prKey(pr('/work/app')), prKey(pr('/play/app')));
	assert.equal(prKey({ repo: 'team/app', number: 1 }), 'team/app#1');
});
