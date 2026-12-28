import assert from 'node:assert/strict';
import { test } from 'node:test';
import type { BurnupDay } from '../../client/anvil/v1/issue_pb.ts';
import { PAD, burnup, nearestDay } from './burnup.ts';

const DAY = 86_400_000;
const days = [1, 3, 4].map((scope, n) => ({ dayMs: BigInt(n * DAY), scope, done: n })) as BurnupDay[];

void test('the burnup fills the frame it is given, from the first day to the later of now and the finish', () => {
	for (const [width, height] of [[600, 180], [343, 200]]) {
		const now = burnup({ burnup: days, finishMs: 0n }, 2 * DAY, width, height)!;
		assert.equal(now.projection, undefined);
		assert.deepEqual([now.slots[0].x, now.slots[2].x, now.today], [PAD, width - PAD, width - PAD]);
		assert.equal(now.scope.split(' ')[2], `${width - PAD},${PAD}`, 'the largest scope is at the top');
		assert.equal(now.done.split(' ')[0], `${PAD},${height - PAD}`, 'none done is at the bottom');

		const later = burnup({ burnup: days, finishMs: BigInt(4 * DAY) }, 2 * DAY, width, height)!;
		assert.deepEqual([later.today, later.projection?.x2, later.projection?.y2], [width / 2, width - PAD, PAD]);
	}
	assert.equal(burnup({ burnup: [], finishMs: 0n }, 0, 600, 180), undefined);
});

void test('a tap picks the nearest day, wherever it lands', () => {
	const { slots } = burnup({ burnup: days, finishMs: 0n }, 2 * DAY, 216, 100)!;
	const at = (x: number) => Number(nearestDay(slots, x)!.d.dayMs) / DAY;
	assert.deepEqual([-50, 8, 57, 59, 157, 159, 400].map(at), [0, 0, 0, 1, 1, 2, 2]);
	assert.equal(nearestDay([], 5), undefined);
});
