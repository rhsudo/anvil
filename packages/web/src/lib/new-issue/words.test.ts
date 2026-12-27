import assert from 'node:assert/strict';
import { test } from 'node:test';
import { asWritten } from './words.ts';

void test('an issue as written: the first line is the title, the rest its text, and one line alone is both', () => {
	assert.deepEqual(asWritten('\n Diffs are slow \r\n\n- one\n  - two\n'), { title: 'Diffs are slow', body: '- one\n  - two' });
	assert.deepEqual(asWritten(' Diffs are slow\n\n'), { title: 'Diffs are slow', body: 'Diffs are slow' });
	assert.deepEqual(asWritten('  \n'), { title: '', body: '' });
});
