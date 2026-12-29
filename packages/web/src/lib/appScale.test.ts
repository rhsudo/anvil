import assert from 'node:assert/strict';
import { test } from 'node:test';
import { PHONE_SCALES, SCALES, drawPhoneScale, nextScale, parseScale } from './appScale.ts';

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

void test("a phone's size is one of its own steps, else 100%", () => {
	for (const s of PHONE_SCALES) assert.equal(parseScale(String(s), PHONE_SCALES), s);
	for (const bad of [null, '', 'big', '200']) assert.equal(parseScale(bad, PHONE_SCALES), 100);
});

void test('the page is drawn at the size, and says when it is smaller, for its fields to keep their 16 px', () => {
	const style = new Map<string, string>();
	const root = { style: { setProperty: (k: string, v: string) => void style.set(k, v) }, dataset: {} as Record<string, string> };
	const drawn = (percent: number) => {
		drawPhoneScale(percent, root as unknown as HTMLElement);
		return [style.get('zoom'), style.get('--phone-scale'), root.dataset.phoneScale];
	};
	assert.deepEqual(drawn(90), ['0.9', '0.9', 'small']);
	assert.deepEqual(drawn(125), ['1.25', '1.25', '']);
	assert.deepEqual(drawn(100), ['', '1', '']);
});
