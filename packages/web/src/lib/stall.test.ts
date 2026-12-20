import { test } from 'node:test';
import assert from 'node:assert/strict';
import { stallLabel } from './stall.ts';

void test('labels a stalled review and session in local HH:MM', () => {
	const at = new Date(2026, 0, 2, 9, 5).getTime();
	assert.equal(stallLabel(true, at), 'review: no output since 09:05');
	assert.equal(stallLabel(false, at), 'no reply from the model since 09:05');
});
