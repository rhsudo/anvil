// The dock following a verifier (ui/src/lib/follow.ts).
import assert from 'node:assert/strict';
import { test } from 'node:test';
import { verifierToFollow } from './follow.ts';

const group = { id: 'g', purpose: 'group', running: true, goalId: 'goal-1' };
const verifier = (goalId: string, running = true) => ({ id: 'v', purpose: 'verify', running, goalId });

void test('a verifier that starts opens in the dock, whatever the dock shows', () => {
	assert.equal(verifierToFollow([group], [group, verifier('goal-1')]), 'v');
	// Listed a moment before its round names its goal: followed once it does.
	assert.equal(verifierToFollow([group], [group, verifier('')]), undefined);
	assert.equal(verifierToFollow([group, verifier('')], [group, verifier('goal-1')]), 'v');
});

void test('once followed it is not followed again, and an ended or other session never is', () => {
	assert.equal(verifierToFollow([group, verifier('goal-1')], [group, verifier('goal-1')]), undefined);
	assert.equal(verifierToFollow([group], [group, verifier('goal-1', false)]), undefined);
	assert.equal(verifierToFollow([], [group]), undefined);
});
