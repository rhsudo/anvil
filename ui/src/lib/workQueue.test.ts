import { test } from 'node:test';
import assert from 'node:assert/strict';
import { limitNote } from './workQueue.ts';

void test('the open-PR limit holding a started queue with items waiting says so; nothing else does', () => {
	const at = 'Waiting: 3 of 3 PRs open. Merge one to start the next.';
	assert.equal(limitNote(true, 1, 3, 3), at);
	assert.equal(limitNote(true, 2, 4, 3), 'Waiting: 4 of 3 PRs open. Merge one to start the next.');
	assert.equal(limitNote(true, 1, 2, 3), '', 'below the limit');
	assert.equal(limitNote(false, 1, 3, 3), '', 'stopped');
	assert.equal(limitNote(true, 0, 3, 3), '', 'nothing waiting');
	assert.equal(limitNote(true, 1, 0, 0), '', 'no limit known');
});
