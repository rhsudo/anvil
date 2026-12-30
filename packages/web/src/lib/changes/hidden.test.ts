import assert from 'node:assert/strict';
import { test } from 'node:test';
import { keysOf, stillHidden, youRead, type Change, type Kept } from './hidden.ts';

const change = (c: Partial<Change>): Change => ({ path: 'a.ts', reason: 'quiet', label: 'Comments only', key: 'h0', readBefore: false, lines: 2, rangeLabel: 'L2–8', oldStart: 2, oldEnd: 8, newStart: 12, newEnd: 18, ...c });
const read = (key: string, more: Partial<Change> = {}) => change({ reason: 'read-before', label: 'Read before', key, readBefore: true, ...more });
const nothing = (): Kept => ({ spots: [] });

void test('what the reader opened leaves the list and counts as read', () => {
	const all = [
		change({ path: 'Cargo.lock', reason: 'lock-file', key: '', lines: 30 }),
		change({ path: 'new.txt', reason: 'renamed', key: '', lines: 0 }),
		change({ path: 'all.ts', key: '' }),
		change({}),
		change({ key: 'h1', readBefore: true }),
		read('h2')
	];
	assert.equal(youRead(50, stillHidden(all, {}, nothing)), 'You read 12 of 50 changed lines');
	// Each is opened by its own keys, and by no other's.
	for (const c of all) {
		const left = stillHidden(all, { [c.path]: keysOf(c) }, nothing).flatMap((r) => r.changes);
		assert.deepEqual(left, all.filter((o) => o !== c), c.label + c.key);
	}
	// A quiet hunk read before is behind two bars: one opened isn't enough.
	assert.equal(stillHidden([all[4]], { 'a.ts': ['h1'] }, nothing).length, 1);
	// A file opened whole hides none of its hunks.
	assert.deepEqual(stillHidden(all.slice(3), { 'a.ts': ['file'] }, nothing), []);
	assert.equal(youRead(1, []), 'You read 1 of 1 changed line');
});

void test('hunks read before are one row, as the diff folds them, but not one held open', () => {
	const run = [read('h0'), read('h1', { oldStart: 40, oldEnd: 46, newStart: 50, newEnd: 56 }), read('h0', { path: 'b.ts' })];
	const rows = (kept: () => Kept) => stillHidden(run, {}, kept).map((r) => [r.path, r.label, r.at, r.lines]);
	assert.deepEqual(rows(nothing), [
		['a.ts', '2 changes read before', '', 4],
		['b.ts', 'Read before', 'L2–8', 2]
	]);
	// A comment or a jump in its lines holds a hunk open, on the side it is on.
	const second = (kept: Kept) => stillHidden(run.slice(0, 2), {}, () => kept).map((r) => r.changes[0].key);
	assert.deepEqual(second({ spots: ['after:50'] }), ['h0']);
	assert.deepEqual(second({ spots: ['before:50'] }), ['h0'], 'one row for both');
	assert.deepEqual(second({ spots: ['before:46'] }), ['h0']);
	assert.deepEqual(second({ spots: [], aim: { start: 14, end: 14 } }), ['h1']);
	// A quiet bar stays shut whatever it holds.
	assert.equal(stillHidden([change({})], {}, () => ({ spots: ['after:12'] })).length, 1);
});
