import assert from 'node:assert/strict';
import { test } from 'node:test';
import { NO_LANE, goalOf, laneLine, laneOf, laneOrder, matches, mayFile, priorityRank, runningGoals } from './board.ts';

const issue = (over: Partial<{ id: string; type: string; state: string }> = {}) => ({ id: 'i1', type: 'bug', state: 'open', ...over });
const goal = (progress: string, over: Partial<{ issueId: string; continuedById: string }> = {}) => ({ issueId: 'i1', progress, continuedById: '', ...over });

void test('an issue without a goal waits in the inbox, an idea too; a parked one in parked', () => {
	assert.equal(laneOf(issue(), undefined, []), 'inbox');
	assert.equal(laneOf(issue({ type: 'idea' }), undefined, []), 'inbox');
	assert.equal(laneOf(issue({ state: 'parked' }), undefined, []), 'parked');
	assert.equal(laneOf(issue(), goal('setup_cancelled'), []), 'inbox');
});

void test('the goal moves it: setup shapes, ready builds, a closed group waits on review, done or ended is done', () => {
	assert.equal(laneOf(issue(), goal('setup'), []), 'shaping');
	assert.equal(laneOf(issue(), goal('facts_accepted'), []), 'shaping');
	assert.equal(laneOf(issue(), goal('ready'), [{ state: 'not_started' }]), 'building');
	assert.equal(laneOf(issue(), goal('ready'), [{ state: 'done' }, { state: 'closed' }]), 'review');
	assert.equal(laneOf(issue(), goal('ready'), [{ state: 'closed' }, { state: 'running' }]), 'building');
	assert.equal(laneOf(issue(), goal('done'), []), 'done');
	assert.equal(laneOf(issue(), goal('ended'), []), 'done');
	assert.equal(laneOf(issue({ state: 'closed' }), goal('ready'), [{ state: 'running' }]), 'done');
});

void test("an issue's goal is the one continuing the others", () => {
	const old = goal('ended', { continuedById: 'g2' });
	const now = goal('ready');
	assert.equal(goalOf(issue(), [old, now, goal('setup', { issueId: 'other' })]), now);
	assert.equal(goalOf(issue({ id: 'none' }), [old]), undefined);
});

void test("lanes sort in their repository's order, names it lacks after, and no lane last", () => {
	const order = ['Later', '10 · Local forge', 'Now'];
	const lanes = [NO_LANE, 'Now', 'Gone 2', 'Later', 'Gone 10', '10 · Local forge'];
	assert.deepEqual(lanes.sort(laneOrder(order)), ['Later', '10 · Local forge', 'Now', 'Gone 10', 'Gone 2', NO_LANE]);
});

void test("the reader's order wins over the number in a name", () => {
	assert.deepEqual(['2 · Now', '10 · Later'].sort(laneOrder(['10 · Later', '2 · Now'])), ['10 · Later', '2 · Now']);
});

void test("a lane's goal shows as its first line with words, a heading's #s off", () => {
	assert.equal(laneLine('\n\n## Ship lanes\n\nMore.'), 'Ship lanes');
	assert.equal(laneLine('Plain first line\nsecond'), 'Plain first line');
	assert.equal(laneLine('  \n'), '');
});

void test("filing on itsaplan is hidden only once its status says signed out", () => {
	assert.equal(mayFile(undefined), true);
	assert.equal(mayFile({ signedIn: true }), true);
	assert.equal(mayFile({ signedIn: false }), false);
});

void test('priority ranks urgent first and none after low', () => {
	assert.deepEqual(['', 'low', 'urgent', 'medium', 'high'].sort((a, b) => priorityRank(a) - priorityRank(b)), ['urgent', 'high', 'medium', 'low', '']);
});

void test('a search matches every word anywhere in the fields, case aside; an empty one matches all', () => {
	const fields = ['Stop orchestrating leaves the queue Started', 'ANVI-272', '3 · Goal lifecycle'];
	assert.ok(matches(fields, ''));
	assert.ok(matches(fields, 'queue anvi-272'));
	assert.ok(matches(fields, 'LIFECYCLE stop'));
	assert.ok(!matches(fields, 'queue merge'));
});

void test("an issue's running goals are its goals being set up or built, never ended, done or another issue's", () => {
	const goals = ['setup', 'facts_accepted', 'ready', 'done', 'ended', 'setup_cancelled'].map((p) => goal(p));
	assert.deepEqual(runningGoals([...goals, goal('ready', { issueId: 'other' })], 'i1').map((g) => g.progress), ['setup', 'facts_accepted', 'ready']);
});
