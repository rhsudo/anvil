import assert from 'node:assert/strict';
import { test } from 'node:test';
import { overviewRow, type ServerRow } from './overviewRows.ts';

const server = (over: Partial<ServerRow> = {}): ServerRow => ({
	id: 'merge|1',
	member: { url: 'https://forgejo/team/app/pulls/1', title: 'Retry uploads', number: 1, repo: 'team/app' },
	reasons: [],
	person: '',
	mergeNotes: [],
	since: 0n,
	sinceLabel: 'since review was requested',
	waiting: '2 d',
	stale: false,
	staleLabel: 'Stale',
	staleTitle: 'Over two working days',
	description: '',
	title: '',
	link: '',
	...over
});

void test('the server tones become the design system tones; an unknown one is muted', () => {
	const tones = (['review', 'danger', 'warning', 'success', 'info', 'new'] as const).map((tone) => ({ label: tone, tone }));
	const row = overviewRow(server({ reasons: tones }), '/pr/team/app/1');
	assert.deepEqual(
		row.reasons.map((r) => r.tone),
		['review', 'danger', 'warn', 'ok', 'info', 'muted']
	);
});

void test("a row's own title replaces the PR's, and the stale words come only with a stale row", () => {
	assert.equal(overviewRow(server(), '').title, 'Retry uploads');
	assert.equal(overviewRow(server(), '').stale, undefined);
	const branch = overviewRow(server({ title: 'main is failing after #2 merged', stale: true }), '');
	assert.equal(branch.title, 'main is failing after #2 merged');
	assert.deepEqual(branch.stale, { label: 'Stale', title: 'Over two working days' });
});
