import assert from 'node:assert/strict';
import { test } from 'node:test';
import { bytesOf, edit, keyOf, paste, withCtrl } from './typing.ts';

/** What the program is sent as the text box goes through `texts`, from the prototype's log on an iPhone. */
function sent(texts: string[], shell = false) {
	let box = '';
	return texts.map((text) => {
		const bytes = bytesOf(edit(box, text, shell), true);
		box = text;
		return bytes;
	});
}

void test('letters and deletes go one by one', () => {
	assert.deepEqual(sent(['h', 'hi', 'hi ', 'hi', 'h', '']), ['h', 'i', ' ', '\x7f', '\x7f', '\x7f']);
	assert.deepEqual(sent(['one two', 'one ']), ['one two', '\x7f\x7f\x7f']);
	assert.deepEqual(sent(['same', 'same']), ['same', '']);
});

void test('a phrase dictated again is deleted back to where it changed', () => {
	assert.deepEqual(sent(['Right', 'Write a', 'Write a test', 'Write a test.']), ['Right', '\x7f'.repeat(5) + 'Write a', ' test', '.']);
});

void test('an emoji is one delete in an agent, and one per code point in a shell', () => {
	const family = '👨‍👩‍👧';
	assert.deepEqual(sent([family, '']), [family, '\x7f']);
	assert.deepEqual(sent([family, ''], true), [family, '\x7f'.repeat(5)]);
	assert.deepEqual(sent(['👍', '👍🏽']), ['👍', '\x7f👍🏽']);
	assert.deepEqual(sent(['👍', '👍🏽'], true), ['👍', '🏽']);
	// An accent typed after its letter.
	assert.deepEqual(sent(['e', 'e\u0301']), ['e', '\x7fe\u0301']);
});

void test('several lines are one paste, which can not end itself', () => {
	assert.deepEqual(sent(['a\nb']), ['\x1b[200~a\rb\x1b[201~']);
	assert.equal(paste('a\r\nb', false), 'a\rb');
	assert.equal(paste('a\x1b[201~rm x\n', true), '\x1b[200~a[201~rm x\r\x1b[201~');
	assert.deepEqual(sent(['a', 'a\n']), ['a', '\n']);
});

void test('Ctrl goes with a letter', () => {
	assert.deepEqual(['c', 'C', 'r', '[', ' ', '1'].map(withCtrl), ['\x03', '\x03', '\x12', '\x1b', '\0', '1']);
});

void test("a keyboard's own keys send what the row's do, and its letters go to the text box", () => {
	const held = { shiftKey: false, ctrlKey: false, altKey: false, metaKey: false };
	assert.equal(keyOf({ ...held, key: 'ArrowUp' }), '\x1b[A');
	assert.equal(keyOf({ ...held, key: 'Tab', shiftKey: true }), '\x1b[Z');
	assert.equal(keyOf({ ...held, key: 'Enter', shiftKey: true }), '\x1b\r');
	assert.equal(keyOf({ ...held, key: 'd', ctrlKey: true }), '\x04');
	for (const key of ['a', 'Backspace', 'Shift', 'Control']) assert.equal(keyOf({ ...held, key }), undefined, key);
	assert.equal(keyOf({ ...held, key: 'v', metaKey: true }), undefined);
});
