import assert from 'node:assert/strict';
import { test } from 'node:test';
import { isPhone, isPhoneWindow } from './phone.ts';

const device = (width: number, height: number, touch: boolean, more = {}) => ({ matchMedia: (query: string) => ({ matches: query === '(pointer: coarse)' && touch }), screen: { width, height }, ...more });

void test('a phone is a small touch screen, either way up; the app never is one', () => {
	assert.equal(isPhone(device(390, 844, true)), true);
	assert.equal(isPhone(device(844, 390, true)), true);
	assert.equal(isPhone(device(820, 1180, true)), false, 'an iPad');
	assert.equal(isPhone(device(1440, 900, false)), false, 'a computer');
	assert.equal(isPhone(device(500, 400, false)), false, 'a tiny screen with a mouse');
	assert.equal(isPhone(device(390, 844, true, { __TAURI_INTERNALS__: {} })), false, 'the app');
});

/** A window of this size: it answers a list of `(max-width: …px)` and `(max-height: …px)`, and nothing else. */
const sized = (width: number, height: number, more = {}) => ({
	matchMedia: (query: string) => ({
		matches: query.split(',').some((part) => {
			const [, side, px] = /^\s*\(max-(width|height): ([\d.]+)px\)$/.exec(part) ?? assert.fail(`not a size: ${part}`);
			return (side === 'width' ? width : height) <= Number(px);
		})
	}),
	...more
});

void test("a browser's window size picks the layout; the app is always the desktop's", () => {
	assert.equal(isPhoneWindow(sized(390, 844)), true, 'a phone');
	assert.equal(isPhoneWindow(sized(844, 390)), true, 'a phone on its side');
	assert.equal(isPhoneWindow(sized(639, 900)), true, 'a very narrow window on a computer');
	assert.equal(isPhoneWindow(sized(640, 480)), false, 'the smallest desktop window');
	assert.equal(isPhoneWindow(sized(820, 1180)), false, 'an iPad');
	assert.equal(isPhoneWindow(sized(653, 413)), true, 'a browser as small as the app at 150%');
	assert.equal(isPhoneWindow(sized(653, 413, { __TAURI_INTERNALS__: {} })), false, 'the app at 150%');
});
