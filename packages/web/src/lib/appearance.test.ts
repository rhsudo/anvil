import assert from 'node:assert/strict';
import { test } from 'node:test';
import { KEYS, LEVELS, levelOf, QUIET_DEFAULT, readAppearance } from './appearance.ts';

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

void test("today's default reads Standard, and any other saved set keeps its values", () => {
	const saved = (quiet: object) => readAppearance(JSON.stringify({ quiet }), 'desktop').quiet;
	assert.equal(levelOf(readAppearance(null, 'phone').quiet).label, 'Standard');
	for (const level of LEVELS) {
		assert.deepEqual(saved(level.quiet), level.quiet);
		assert.equal(levelOf(saved(level.quiet)).id, level.id);
	}
	const own = { whitespace: true, formatting: false, comments: true, imports: false, sortedImports: false };
	assert.deepEqual(saved(own), own);
	assert.equal(levelOf(own).label, 'Custom');
	// Formatting hides whitespace whatever its own switch says: that is Standard, and the switch keeps its value.
	const covered = { ...QUIET_DEFAULT, whitespace: false };
	assert.equal(levelOf(saved(covered)).id, 'standard');
	assert.equal(saved(covered).whitespace, false);
});

void test('each level hides what the one before it does', () => {
	for (const [i, level] of LEVELS.entries())
		for (const [key, on] of Object.entries(LEVELS[i - 1]?.quiet ?? {})) assert.ok(!on || level.quiet[key as keyof typeof level.quiet], `${level.id} ${key}`);
});
