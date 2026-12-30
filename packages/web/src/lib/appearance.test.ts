import assert from 'node:assert/strict';
import { test } from 'node:test';
import { KEYS, QUIET_DEFAULT, readAppearance } from './appearance.ts';

void test('the phone is always unified and wraps until told not to; the desktop keeps its own', () => {
	assert.notEqual(KEYS.phone, KEYS.desktop);
	assert.deepEqual(readAppearance(null, 'phone'), { layout: 'unified', wrap: true, quiet: QUIET_DEFAULT });
	assert.deepEqual(readAppearance(null, 'desktop'), { layout: 'unified', wrap: false, quiet: QUIET_DEFAULT });
	const saved = JSON.stringify({ layout: 'split', wrap: false, quiet: { comments: true, whitespace: 'no' } });
	assert.deepEqual(readAppearance(saved, 'phone'), { layout: 'unified', wrap: false, quiet: { ...QUIET_DEFAULT, comments: true } });
	assert.deepEqual(readAppearance(saved, 'desktop'), { layout: 'split', wrap: false, quiet: { ...QUIET_DEFAULT, comments: true } });
	assert.equal(readAppearance(saved, 'desktop').quiet.sortedImports, false, 'a choice saved before a switch existed has it off');
});

void test('settings that cannot be read are the defaults', () => {
	for (const text of ['{', 'null', '3']) assert.equal(readAppearance(text, 'phone').wrap, true);
});
