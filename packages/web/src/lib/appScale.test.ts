import assert from 'node:assert/strict';
import { test } from 'node:test';
import { SCALES, nextScale, parseScale } from './appScale.ts';

void test('a stored scale is one of the steps, else 100%', () => {
	for (const s of SCALES) assert.equal(parseScale(String(s)), s);
	for (const bad of [null, undefined, '', '0', '5', '1000', 'big', 'NaN']) assert.equal(parseScale(bad), 100);
});

void test('stepping goes one size at a time and stops at both ends', () => {
	assert.equal(nextScale(100, 1), 110);
	assert.equal(nextScale(100, -1), 90);
	assert.equal(nextScale(SCALES[0], -1), undefined);
	assert.equal(nextScale(SCALES[SCALES.length - 1], 1), undefined);
});
