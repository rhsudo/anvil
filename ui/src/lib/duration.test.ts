import { test } from 'node:test';
import assert from 'node:assert/strict';
import { short } from './duration.ts';

void test('a duration shows its largest whole unit', () => {
	assert.deepEqual(
		[0, 40_000, 12 * 60_000, 5 * 3_600_000 + 59 * 60_000, 2 * 86_400_000 + 3_600_000, -5].map(short),
		['0s', '40s', '12m', '5h', '2d', '0s']
	);
});
