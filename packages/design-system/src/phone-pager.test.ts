// The pager's sums and the browser rules it rests on; e2e/phone-board.spec.ts swipes it. Run with the package's tests: `npm test`.
import assert from 'node:assert/strict';
import { test } from 'node:test';
import { pager, pagerNames, pagerPage } from './mobile/classes.ts';
import { pageAt } from './mobile/pager.ts';

void test('the current page is the one that shows most of itself, past either end too', () => {
	assert.deepEqual([0, 180, 200, 390, 1170].map((left) => pageAt(left, 390, 4)), [0, 0, 1, 1, 3]);
	assert.equal(pageAt(-40, 390, 4), 0);
	assert.equal(pageAt(1240, 390, 4), 3);
	assert.equal(pageAt(0, 0, 4), 0, 'not drawn yet');
});

void test('a swipe settles on a page, one at a time, and each page is a screen wide and scrolls by itself', () => {
	const has = (classes: string, ...wanted: string[]) => assert.deepEqual(wanted.filter((name) => !classes.split(' ').includes(name)), []);
	has(pager, 'snap-x', 'snap-mandatory', 'overflow-x-auto', 'overflow-y-hidden');
	has(pagerPage, 'snap-start', 'snap-always', 'w-full', 'flex-none', 'overflow-y-auto');
	has(pagerNames, 'relative', 'overflow-x-auto');
});
