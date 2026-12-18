import { test } from 'node:test';
import assert from 'node:assert/strict';
import { byTitle, endedLabel, inboxQuery } from './since.ts';

void test('says why an item ended in plain words', () => {
	assert.equal(endedLabel('ready'), 'finished');
	assert.equal(endedLabel('done'), 'finished');
	assert.equal(endedLabel('setup_cancelled'), 'setup cancelled');
	assert.equal(endedLabel('unstartable'), "couldn't start");
	assert.equal(endedLabel('some_new_state'), 'some new state');
});

void test('groups decisions under what they were for, in order', () => {
	const groups = byTitle([
		{ title: 'A', n: 1 },
		{ title: '', n: 2 },
		{ title: 'A', n: 3 }
	]);
	assert.deepEqual(
		groups.map(([t, l]) => [t, l.map((d) => d.n)]),
		[
			['A', [1, 3]],
			['Other', [2]]
		]
	);
});

void test('opens a wait on the Inbox page with its value encoded', () => {
	assert.equal(inboxQuery('step=g1 1.2'), 'step=g1+1.2');
	assert.equal(inboxQuery('thread=abc'), 'thread=abc');
});
