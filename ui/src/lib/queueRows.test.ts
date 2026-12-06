import assert from 'node:assert/strict';
import { test } from 'node:test';
import { queueRow, type ServerQueueRow } from './queueRows.ts';

const member = {
	url: 'https://forgejo/team/app/pulls/1',
	title: 'Retry uploads',
	number: 1,
	repo: 'team/app',
	author: 'ana',
	role: 'review-requested',
	state: 'open',
	merged: false,
	isDraft: false,
	labels: ['bug'],
	additions: 3,
	deletions: 1
};
const server = (over: Partial<ServerQueueRow> = {}): ServerQueueRow => ({ member, conflict: 'clear', backLine: '', unread: '', age: '2 d', ...over });

void test('the review tone is mapped and its details kept; conflicts only when the server says so', () => {
	const row = queueRow(server({ reviewStatus: { label: 'Changes requested', tone: 'warning', details: 'ben asked for tests' }, conflict: 'conflicts' }), true, '/pr/team/app/1');
	assert.deepEqual(row.review, { label: 'Changes requested', tone: 'warn', details: ['ben asked for tests'] });
	assert.equal(row.conflict, true);
	assert.equal(queueRow(server({ conflict: 'computing' }), false, '').conflict, false);
});

void test('checks show only once there are some; a briefing state the design system lacks reads as none', () => {
	assert.equal(queueRow(server({ checks: { passed: 0, failed: 0, running: 0, total: 0 } }), false, '').checks, undefined);
	assert.deepEqual(queueRow(server({ checks: { passed: 1, failed: 1, running: 2, total: 4 } }), false, '').checks, { passed: 1, total: 4, failed: 1, running: true });
	const b = { status: 'paused', summary: '', systems: [], priorities: [], error: '', model: '', stale: false };
	assert.equal(queueRow(server({ briefing: b }), false, '').briefing?.status, 'none');
});
