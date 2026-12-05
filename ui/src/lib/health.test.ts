// The failed banner's state (ui/src/lib/health.ts).
import assert from 'node:assert/strict';
import { test } from 'node:test';
import { type Health, onHealthEvent } from './health.ts';

void test('a failure shows until a tick from a restarted Anvil clears it', () => {
	const s: Health = { tick: 0, failed: '', streamError: 'stream closed' };
	onHealthEvent(s, { tick: 0n, failed: 'reached max restart intensity' });
	assert.deepEqual(s, { tick: 0, failed: 'reached max restart intensity', streamError: '' });
	onHealthEvent(s, { tick: 4n, failed: '' });
	assert.deepEqual(s, { tick: 4, failed: '', streamError: '' });
});
