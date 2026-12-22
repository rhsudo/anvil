import { test } from 'node:test';
import assert from 'node:assert/strict';
import { aiSessions } from './aiSessions.ts';

void test('every running AI session, with how long it ran and how it is stopped; shells and ended ones are left out', () => {
	const at = '2026-12-14T10:00:00Z';
	const now = Date.parse(at) + 12 * 60_000;
	const s = (id: string, kind: string, purpose: string, state: string, running = true) => ({ id, kind, purpose, state, running, startedAt: at, goalId: purpose ? 'g' : '' });
	const got = aiSessions(
		[
			s('r', 'pi', 'review', 'running'),
			s('g', 'pi', 'work', 'running'),
			s('c', 'claude', 'work', 'crashing'),
			s('o', 'claude', '', ''),
			s('sh', 'shell', '', ''),
			s('e', 'claude', 'work', 'closed', false)
		],
		now
	).map(({ s, elapsed, stop }) => [s.id, elapsed, stop]);
	assert.deepEqual(got, [
		['r', '12m', 'pause'],
		['g', '12m', 'pause'],
		['c', '12m', undefined],
		['o', '12m', 'stop']
	]);
});
