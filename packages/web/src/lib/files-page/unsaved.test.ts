import assert from 'node:assert/strict';
import { test } from 'node:test';
import { forgetEdit, keepEdit, unsavedEdit } from './unsaved.ts';

void test('an edit is kept by folder and file with the version it started from, a blank one too', () => {
	const held = new Map<string, string>();
	const s = { getItem: (k: string) => held.get(k) ?? null, setItem: (k: string, v: string) => void held.set(k, v), removeItem: (k: string) => void held.delete(k) } as unknown as Storage;
	assert.equal(keepEdit('/r', 'a.ts', { text: 'one', hash: 'h1' }, s), true);
	keepEdit('/r', 'b.ts', { text: '', hash: 'h2' }, s);
	assert.deepEqual(unsavedEdit('/r', 'a.ts', s), { text: 'one', hash: 'h1' });
	assert.deepEqual(unsavedEdit('/r', 'b.ts', s), { text: '', hash: 'h2' });
	assert.equal(unsavedEdit('/other', 'a.ts', s), undefined);
	forgetEdit('/r', 'a.ts', s);
	assert.equal(unsavedEdit('/r', 'a.ts', s), undefined);
	for (const damaged of ['{', '3', '{"text":1}']) {
		held.set([...held.keys()][0], damaged);
		assert.equal(unsavedEdit('/r', 'b.ts', s), undefined);
	}
});

void test('a full or blocked storage says so, and the edit is in no log', (t) => {
	const log = t.mock.method(console, 'error', () => {});
	const refuse = (_: string, v = '') => {
		throw new DOMException(`no room for ${v}`, 'QuotaExceededError');
	};
	const s = { getItem: refuse, setItem: refuse, removeItem: refuse } as unknown as Storage;
	assert.equal(keepEdit('/r', 'a.ts', { text: 'a secret', hash: 'h' }, s), false);
	assert.equal(unsavedEdit('/r', 'a.ts', s), undefined);
	forgetEdit('/r', 'a.ts', s);
	assert.equal(log.mock.callCount(), 1);
	assert.doesNotMatch(JSON.stringify(log.mock.calls.map((c) => c.arguments)), /a secret/);
});
