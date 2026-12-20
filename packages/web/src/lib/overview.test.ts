// The Overview's filter and shaping helpers (overview.ts): they choose and word what the server counted; they count
// nothing themselves.
import assert from 'node:assert/strict';
import { test } from 'node:test';
import {
	activityVerb,
	breakdownSlices,
	burnupChart,
	inRepo,
	issueStateTone,
	mainCiTile,
	nowCard,
	prCiWord,
	prRowInRepo,
	throughputChart
} from './overview.ts';

void test('a repository filter: empty keeps everything, else the same folder only', () => {
	assert.equal(inRepo('', '/a/app'), true);
	assert.equal(inRepo('/a/app', '/a/app'), true);
	assert.equal(inRepo('/a/app', '/a/other'), false);
	assert.equal(inRepo('/a/app', ''), false);
});

void test('a PR row: a forge row by its owner/name, a Local PR by the folder in its url', () => {
	assert.equal(prRowInRepo('', '', 'team/app', 'https://f/team/app/pulls/1'), true);
	assert.equal(prRowInRepo('/a/app', 'team/app', 'team/app', 'https://f/team/app/pulls/1'), true);
	assert.equal(prRowInRepo('/a/app', 'team/app', 'team/web', 'https://f/team/web/pulls/1'), false);
	assert.equal(prRowInRepo('/a/app', '', 'team/app', 'https://f/team/app/pulls/1'), false, 'no forge: no forge row');
	assert.equal(prRowInRepo('/a/app', '', 'app', 'local:/a/app#3'), true);
	assert.equal(prRowInRepo('/a/app', '', 'other', 'local:/a/other#3'), false);
	assert.equal(prRowInRepo('/a/app', '', 'x', 'local:/a/app#b#12'), false, 'the folder is all before the last #');
});

void test('throughput: weeks (or days) become categories, created and closed bars, merged a line', () => {
	const week = (ms: number, created: number, closed: number, merged: number) => ({
		startMs: BigInt(ms),
		created,
		closed,
		merged
	});
	const c = throughputChart([week(1, 2, 1, 0), week(2, 0, 3, 4)], (ms) => `w${ms}`);
	assert.deepEqual(c, {
		categories: ['w1', 'w2'],
		bars: [
			{ label: 'Created', values: [2, 0] },
			{ label: 'Closed', values: [1, 3] }
		],
		line: { label: 'Merged', values: [0, 4] }
	});
	assert.deepEqual(throughputChart([], String).categories, []);
});

void test('breakdown: the lane with no name is the Inbox', () => {
	assert.deepEqual(
		breakdownSlices([
			{ label: '', count: 3 },
			{ label: 'Now', count: 1 }
		]),
		[
			{ label: 'Inbox', count: 3 },
			{ label: 'Now', count: 1 }
		]
	);
});

void test("main's CI: none recorded, all green, or the red repositories named", () => {
	const names = (p: string) => p.slice(3);
	const ci = (repo: string, state: number) => ({ repo, state });
	assert.deepEqual(mainCiTile([], names), { value: 'No runs', detail: '' });
	assert.deepEqual(mainCiTile([ci('/a/app', 1)], names), { value: 'No runs', detail: '' });
	assert.deepEqual(mainCiTile([ci('/a/app', 3), ci('/a/web', 1)], names), { value: 'All green', detail: '' });
	assert.deepEqual(mainCiTile([ci('/a/app', 3), ci('/a/web', 2)], names), { value: 'All green', detail: '1 running' });
	assert.deepEqual(mainCiTile([ci('/a/app', 2), ci('/a/web', 1)], names), { value: 'Running', detail: '1 running' });
	assert.deepEqual(mainCiTile([ci('/a/app', 4), ci('/a/web', 4), ci('/a/x', 3)], names), {
		value: '2 red',
		detail: 'app, web'
	});
});

void test('a Now card: group N of M, its step progress and how long its session runs', () => {
	const now = 10 * 3_600_000;
	const card = { groupN: 2, groups: 3, stepsDone: 1, stepsTotal: 4, startedMs: BigInt(now - 2 * 3_600_000) };
	assert.deepEqual(nowCard(card, now), { group: 'Group 2 of 3', progress: 25, running: '2h' });
	assert.deepEqual(nowCard({ ...card, stepsTotal: 0, stepsDone: 0, startedMs: 0n }, now), {
		group: 'Group 2 of 3',
		progress: 0,
		running: ''
	});
});

void test('words for an issue state and a PR CI', () => {
	assert.deepEqual(issueStateTone(1), { tone: 'open', word: 'Open' });
	assert.deepEqual(issueStateTone(2), { tone: 'review', word: 'In progress' });
	assert.deepEqual(issueStateTone(3), { tone: 'muted', word: 'Closed' });
	assert.deepEqual(issueStateTone(4), { tone: 'warn', word: 'Parked' });
	assert.equal(prCiWord(2), 'CI passed');
	assert.equal(prCiWord(3), 'CI failed');
	assert.equal(prCiWord(1), '');
});

void test('an activity row words its event: a verb for each known kind, the raw kind spaced otherwise', () => {
	assert.equal(activityVerb('ready'), 'marked ready');
	assert.equal(activityVerb('state'), 'moved');
	assert.equal(activityVerb('lane'), 'set the lane of');
	assert.equal(activityVerb('created'), 'created');
	assert.equal(activityVerb('merge_ready'), 'merge ready');
	assert.equal(activityVerb('pr'), 'opened');
	assert.equal(activityVerb('progress'), 'recorded progress on');
	assert.equal(activityVerb('ci'), 'ran CI on');
	assert.equal(activityVerb('title'), 'retitled');
});

void test('the burnup shows the last 2, 4 or 12 weeks of the days the server sent, scope and done', () => {
	const days = Array.from({ length: 84 }, (_, i) => ({ dayMs: BigInt(i), scope: i + 10, done: i }));
	const label = (ms: number) => `d${ms}`;
	const two = burnupChart(days, 2, label);
	assert.equal(two.categories.length, 14);
	assert.equal(two.categories[0], 'd70');
	assert.equal(two.categories[13], 'd83');
	assert.deepEqual(
		two.series.map((s) => [s.label, s.values[13]]),
		[
			['Scope', 93],
			['Done', 83]
		]
	);
	assert.equal(burnupChart(days, 12, label).categories.length, 84);
	// Fewer days than asked: all of them.
	assert.deepEqual(burnupChart(days.slice(0, 5), 4, label).categories, ['d0', 'd1', 'd2', 'd3', 'd4']);
	assert.deepEqual(burnupChart([], 4, label), { categories: [], series: [{ label: 'Scope', values: [] }, { label: 'Done', values: [] }] });
});
