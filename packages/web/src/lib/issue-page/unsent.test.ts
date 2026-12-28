import assert from 'node:assert/strict';
import { test } from 'node:test';
import { keepComment, unsentComment } from './unsent.ts';

void test('a comment is kept by issue, and a blank one is forgotten', () => {
	const held = new Map<string, string>();
	const s = { getItem: (k: string) => held.get(k) ?? null, setItem: (k: string, v: string) => void held.set(k, v), removeItem: (k: string) => void held.delete(k) } as unknown as Storage;
	keepComment('a', 'Half a tho', s);
	assert.equal(unsentComment('a', s), 'Half a tho');
	assert.equal(unsentComment('b', s), '');
	keepComment('a', ' \n', s);
	assert.equal(held.size, 0);
});

void test('a full or blocked storage stops nothing, and the comment is in no log', (t) => {
	const log = t.mock.method(console, 'error', () => {});
	const refuse = (_: string, v = '') => {
		throw new DOMException(`no room for ${v}`, 'QuotaExceededError');
	};
	const s = { getItem: refuse, setItem: refuse, removeItem: refuse } as unknown as Storage;
	keepComment('a', 'Half a tho', s);
	keepComment('a', '', s);
	assert.equal(unsentComment('a', s), '');
	assert.equal(log.mock.callCount(), 2);
	assert.doesNotMatch(JSON.stringify(log.mock.calls.map((c) => c.arguments)), /Half a tho/);
});
