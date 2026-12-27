import assert from 'node:assert/strict';
import { test } from 'node:test';
import { NO_LANE, NO_MILESTONE, goalOf, goalWords, laneLine, laneOf, laneOrder, matches, overdue, priorityRank, readyGroup, runningGoals } from './board.ts';

const issue = (over: Partial<{ id: string; type: string; state: string }> = {}) => ({ id: 'i1', type: 'bug', state: 'open', ...over });
const goal = (progress: string, over: Partial<{ issueId: string; continuedById: string }> = {}) => ({ issueId: 'i1', progress, continuedById: '', ...over });

void test("a goal's state in words, as goal_status says it", () => {
	assert.equal(goalWords('waiting_on_ci'), 'waiting on CI');
	assert.equal(goalWords('waiting_to_merge'), 'waiting to merge');
	assert.equal(goalWords('building'), 'building');
});

void test('an issue without a goal waits in the inbox, an idea too; a parked one in parked', () => {
	assert.equal(laneOf(issue(), undefined, []), 'inbox');
	assert.equal(laneOf(issue({ type: 'idea' }), undefined, []), 'inbox');
	assert.equal(laneOf(issue({ state: 'parked' }), undefined, []), 'parked');
	assert.equal(laneOf(issue(), goal('setup_cancelled'), []), 'inbox');
});

void test('the goal moves it: setup shapes, ready builds, a closed group waits on review, done or ended is done', () => {
	assert.equal(laneOf(issue(), goal('setup'), []), 'shaping');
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

void test('milestones sort in their order, no milestone last', () => {
	assert.deepEqual([NO_MILESTONE, '0.2.0', '0.1.0'].sort(laneOrder(['0.2.0', '0.1.0'], NO_MILESTONE)), ['0.2.0', '0.1.0', NO_MILESTONE]);
});

void test("a milestone is overdue from the day after its due day, by the reader's clock", () => {
	assert.equal(overdue('2027-01-15', new Date(2027, 0, 15, 23, 59)), false);
	assert.equal(overdue('2027-01-15', new Date(2027, 0, 16, 0, 0)), true);
	assert.equal(overdue('2027-01-15', new Date(2026, 11, 31)), false);
	assert.equal(overdue('', new Date(2027, 0, 16)), false);
});

void test("the reader's order wins over the number in a name", () => {
	assert.deepEqual(['2 · Now', '10 · Later'].sort(laneOrder(['10 · Later', '2 · Now'])), ['10 · Later', '2 · Now']);
});

void test("a lane's goal shows as its first line with words, a heading's #s off", () => {
	assert.equal(laneLine('\n\n## Ship lanes\n\nMore.'), 'Ship lanes');
	assert.equal(laneLine('Plain first line\nsecond'), 'Plain first line');
	assert.equal(laneLine('  \n'), '');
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
	const goals = ['setup', 'ready', 'done', 'ended', 'setup_cancelled'].map((p) => goal(p));
	assert.deepEqual(runningGoals([...goals, goal('ready', { issueId: 'other' })], 'i1').map((g) => g.progress), ['setup', 'ready']);
});

void test('Ready for work: a ready bug queues, other work needs a goal, an approved goal queues marked or not', () => {
	const ready = (over = {}) => ({ ...issue(over), ready: true });
	const stands = (progress: string, state = progress) => ({ ...goal(progress), state });
	assert.equal(readyGroup(ready(), undefined), 'queue');
	assert.equal(readyGroup(ready({ type: 'work' }), undefined), 'goal');
	assert.equal(readyGroup({ ...issue(), ready: false }, undefined), undefined);
	const started = { type: 'work', state: 'in_progress' };
	assert.equal(readyGroup(ready(started), undefined), undefined);
	assert.equal(readyGroup(ready(started), stands('setup')), 'goal');
	assert.equal(readyGroup(ready(started), stands('setup_cancelled')), 'goal');
	assert.equal(readyGroup(ready(started), stands('ready', 'not_started')), 'queue');
	assert.equal(readyGroup({ ...issue(started), ready: false }, stands('ready', 'not_started')), 'queue');
	assert.equal(readyGroup(ready(started), stands('ready', 'building')), undefined);
});

void test('Ready for work: a queued issue waits its turn, and one running, closed or parked is not there', () => {
	const ready = (over = {}) => ({ ...issue(over), ready: true });
	assert.equal(readyGroup(ready(), undefined, 'queued'), 'queued');
	assert.equal(readyGroup(ready(), undefined, 'running'), undefined);
	assert.equal(readyGroup(ready({ state: 'closed' }), undefined), undefined);
	assert.equal(readyGroup(ready({ state: 'parked' }), undefined), undefined);
});
