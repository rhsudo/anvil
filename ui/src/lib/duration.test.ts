import { test } from 'node:test';
import assert from 'node:assert/strict';
import { compact, short } from './duration.ts';

void test('a duration shows its largest whole unit', () => {
	assert.deepEqual(
		[0, 40_000, 12 * 60_000, 5 * 3_600_000 + 59 * 60_000, 2 * 86_400_000 + 3_600_000, -5].map(short),
		['0s', '40s', '12m', '5h', '2d', '0s']
	);
});

void test('a compact line: the current state and its time, then lead and cycle time when set', () => {
	const h = 3_600_000;
	const at = (state: string, hours: number) => ({ state, startedMs: BigInt(hours * h) });
	const open = { timeline: [at('open', 0)], leadMs: 0n, cycleMs: 0n };
	assert.equal(compact(open, 5 * h), 'Open 5h');
	const closed = { timeline: [at('open', 0), at('in_progress', 48), at('closed', 50)], leadMs: BigInt(50 * h), cycleMs: BigInt(2 * h) };
	assert.equal(compact(closed, 62 * h), 'Closed 12h · lead 2d · cycle 2h');
	assert.equal(compact({ timeline: [at('in_progress', 0)], leadMs: 0n, cycleMs: 0n }, h), 'In progress 1h');
	assert.equal(compact(undefined, 0), '');
	assert.equal(compact({ timeline: [], leadMs: 0n, cycleMs: 0n }, 0), '');
});
