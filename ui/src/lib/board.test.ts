import assert from 'node:assert/strict';
import { test } from 'node:test';
import { goalOf, laneOf } from './board.ts';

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
