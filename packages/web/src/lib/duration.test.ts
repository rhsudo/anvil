import { test } from 'node:test';
import assert from 'node:assert/strict';
import { clock, compact, short } from './duration.ts';

void test('a duration shows its largest whole unit', () => {
	assert.deepEqual(
		[0, 40_000, 12 * 60_000, 5 * 3_600_000 + 59 * 60_000, 2 * 86_400_000 + 3_600_000, -5].map(short),
		['0s', '40s', '12m', '5h', '2d', '0s']
	);
});

void test('a clock time has its age beside it, and its date when it is not today', () => {
	const now = new Date(2026, 5, 15, 21, 59).getTime();
	const shown = (...at: [number, number, number, number, number]) => clock(new Date(...at).toISOString(), now);
	const today = shown(2026, 5, 15, 21, 47);
	assert.match(today, /^\D*(9|21):47\D* · 12m ago$/);
	// Yesterday, though less than 24 hours ago.
	assert.match(shown(2026, 5, 14, 23, 30), /14.*(11|23):30.* · 22h ago$/);
	assert.match(shown(2026, 5, 3, 9, 5), /3.*9:05.* · 12d ago$/);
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
