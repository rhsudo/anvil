import assert from 'node:assert/strict';
import { test } from 'node:test';
import { isPhone } from './phone.ts';

const device = (width: number, height: number, touch: boolean, more = {}) => ({ matchMedia: (query: string) => ({ matches: query === '(pointer: coarse)' && touch }), screen: { width, height }, ...more });

void test('a phone is a small touch screen, either way up; the app never is one', () => {
	assert.equal(isPhone(device(390, 844, true)), true);
	assert.equal(isPhone(device(844, 390, true)), true);
	assert.equal(isPhone(device(820, 1180, true)), false, 'an iPad');
	assert.equal(isPhone(device(1440, 900, false)), false, 'a computer');
	assert.equal(isPhone(device(500, 400, false)), false, 'a tiny screen with a mouse');
	assert.equal(isPhone(device(390, 844, true, { __TAURI_INTERNALS__: {} })), false, 'the app');
});
