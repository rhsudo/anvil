// Where the status bar links each model call (packages/web/src/lib/queueLinks.ts).
import assert from 'node:assert/strict';
import { test } from 'node:test';
import { queueTarget, type QueuedCall } from './queueLinks.ts';

const call = (kind: string, more: Partial<QueuedCall> = {}): QueuedCall => ({ kind, chatId: '', repo: '', ...more });

void test('a guide or review links to its PR tab, or to its local review with the same tab', () => {
	const pr = { owner: 'team', repo: 'app', index: 12 };
	assert.deepEqual(queueTarget(call('guide', { pr })), { to: 'pr', owner: 'team', repo: 'app', index: '12', tab: 'guide' });
	assert.deepEqual(queueTarget(call('review', { pr })), { to: 'pr', owner: 'team', repo: 'app', index: '12', tab: 'review' });
	const local = { owner: '', repo: '', index: 0, local: { path: '/work/app', mode: 'staged', base: 'main' } };
	assert.deepEqual(queueTarget(call('review', { pr: local })), { to: 'local', query: 'path=%2Fwork%2Fapp&mode=staged&base=main&tab=review' });
});

void test('a chat links to itself; a PR\'s briefing to the queue, the Overview\'s to the Overview', () => {
	assert.deepEqual(queueTarget(call('chat', { chatId: 'c1' })), { to: 'chat', id: 'c1' });
	assert.deepEqual(queueTarget(call('briefing')), { to: 'queue' });
	assert.deepEqual(queueTarget(call('overview')), { to: 'overview' });
});

void test('a Pair run opens its own repository, whichever page shows', () => {
	assert.deepEqual(queueTarget(call('pair', { repo: '/work/app' })), { to: 'pair', repo: '/work/app' });
	assert.deepEqual(queueTarget(call('pair')), { to: 'none' });
});

void test('a call with nowhere to go links nowhere, rather than to a broken page', () => {
	assert.deepEqual(queueTarget(call('guide')), { to: 'none' });
	assert.deepEqual(queueTarget(call('chat')), { to: 'none' });
	assert.deepEqual(queueTarget(call('something new')), { to: 'none' });
});
