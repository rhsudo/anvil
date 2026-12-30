// The Overview's filter and shaping helpers (overview.ts): they choose and word what the server counted; they count
// nothing themselves.
import assert from 'node:assert/strict';
import { test } from 'node:test';
import {
	activityVerb,
	breakdownSlices,
	burnupChart,
	forecastWords,
	heldUpChart,
	heldUpNote,
	milestoneBurnup,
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

void test('held up: what merged and what needed a fix per week, lighter from the first week too early to tell', () => {
	const week = (ms: number, fixes: boolean[], tooEarly: boolean) => ({
		weekStartMs: BigInt(ms),
		work: fixes.map((neededFix, i) => ({ $typeName: 'anvil.v1.DashboardMergedWork' as const, subject: 2 as const, subjectId: String(i), title: '', neededFix })),
		tooEarly
	});
	const weeks = [week(1, [true, false, false], false), week(2, [], true), week(3, [false], true)];
	assert.deepEqual(heldUpChart(weeks, String), {
		categories: ['1', '2', '3'],
		bars: [
			{ label: 'Merged', values: [3, 0, 1] },
			{ label: 'Needed a fix', values: [1, 0, 0] }
		],
		soft: { from: 1, label: 'too early to tell' }
	});
	assert.equal(heldUpChart(weeks.slice(0, 1), String).soft, undefined);
});

void test('held up: the note says from when it counts, or that only the last weeks are shown', () => {
	const weeks = [{ weekStartMs: 10n }, { weekStartMs: 17n }];
	assert.match(heldUpNote(0, [], String), /^Nothing to show yet\./);
	assert.match(heldUpNote(12, weeks, String), /recorded since 12; the weeks before are left out\./);
	assert.match(heldUpNote(3, weeks, String), /recorded since 3; only the last 2 weeks are shown\./);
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
	assert.equal(activityVerb('milestone'), 'set the milestone of');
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

void test("a milestone's forecast in words", () => {
	const m = { lateDays: 0, finish: '' };
	assert.deepEqual(forecastWords({ ...m, forecast: 1 }), { tone: 'muted', text: 'No pace yet' });
	assert.deepEqual(forecastWords({ ...m, forecast: 2 }), { tone: 'ok', text: 'On track' });
	assert.equal(forecastWords({ ...m, forecast: 3, lateDays: 1 }).text, 'About 1 day late');
	assert.equal(forecastWords({ ...m, forecast: 3, lateDays: 12 }).text, 'About 12 days late');
	assert.match(forecastWords({ ...m, forecast: 4, finish: '2026-12-16' }).text, /^Done about .*16.*2026$/);
});

void test("a milestone's burnup runs on to a due day ahead and marks it; one off the chart is said instead", () => {
	// 84 days, the first 2026-09-01.
	const first = new Date(2026, 8, 1).getTime();
	const burnup = Array.from({ length: 84 }, (_, i) => ({ dayMs: BigInt(first + i * 86_400_000), scope: 2, done: 1 }));
	const label = (ms: number) => `${new Date(ms).getMonth() + 1}/${new Date(ms).getDate()}`;
	const at = (due: string) => milestoneBurnup({ due, burnup }, label);
	const none = at('');
	assert.equal(none.chart.categories.length, 84);
	assert.deepEqual([none.chart.mark, none.note], [undefined, '']);
	const past = at('2026-09-03').chart;
	assert.deepEqual([past.categories.length, past.mark?.index, past.categories[2]], [84, 2, '9/3']);
	const ahead = at('2026-12-31').chart;
	assert.deepEqual([ahead.categories.length, ahead.mark?.index, ahead.categories.at(-1)], [122, 121, '12/31']);
	assert.equal(ahead.series[0].values.length, 84);
	const before = at('2026-08-31');
	assert.deepEqual([before.chart.categories.length, before.chart.mark], [84, undefined]);
	assert.match(before.note, /^Due .*2026, before the chart's first day\.$/);
	const far = at('9999-01-01');
	assert.deepEqual([far.chart.categories.length, far.chart.mark], [84, undefined]);
	assert.match(far.note, /over a year ahead\.$/);
	assert.deepEqual(milestoneBurnup({ due: '2026-12-31', burnup: [] }, label).chart.categories, []);
});
