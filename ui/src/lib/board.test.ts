import assert from 'node:assert/strict';
import { test } from 'node:test';
import { NO_INITIATIVE, goalOf, initiativeOrder, laneOf, matches, priorityRank } from './board.ts';

const issue = (over: Partial<{ id: string; type: string; state: string }> = {}) => ({ id: 'i1', type: 'bug', state: 'open', ...over });
const goal = (progress: string, over: Partial<{ issueId: string; continuedById: string }> = {}) => ({ issueId: 'i1', progress, continuedById: '', ...over });

void test('an issue without a goal waits in the inbox; an idea in its own lane; a parked one in parked', () => {
	assert.equal(laneOf(issue(), undefined, []), 'inbox');
	assert.equal(laneOf(issue({ type: 'idea' }), undefined, []), 'ideas');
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

void test('initiatives sort by their own numbers, words after numbers, and no initiative last', () => {
	const lanes = ['Ideas', NO_INITIATIVE, '10 · 0.1.0: Local forge', '2 · Untrusted input', 'Any time · UI refactor', '0 · VS Code workbench'];
	assert.deepEqual(lanes.sort(initiativeOrder), ['0 · VS Code workbench', '2 · Untrusted input', '10 · 0.1.0: Local forge', 'Any time · UI refactor', 'Ideas', NO_INITIATIVE]);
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
