import assert from 'node:assert/strict';
import { test } from 'node:test';
import { OVERALL, keep, placeOf, settled, typedIn } from './typed.ts';

const PR = { owner: 'o', repo: 'r', index: 1 };
const line = { path: 'a.ts', side: 'after', line: 3, body: 'Half a tho' };

function storage(refuse = false) {
	const held = new Map<string, string>();
	return {
		held,
		getItem: (k: string) => held.get(k) ?? null,
		setItem: (k: string, v: string) => {
			if (refuse) throw new DOMException(`no room for ${v}`, 'QuotaExceededError');
			held.set(k, v);
		},
		removeItem: (k: string) => void held.delete(k)
	} as unknown as Storage & { held: Map<string, string> };
}

void test('a text is kept by pull request, place and kind until it is dropped', () => {
	const s = storage();
	const texts = [line, { ...line, replyTo: 't1', body: 'A reply' }, { ...line, draft: 'd1', body: 'An edit' }, { ...line, side: 'before', body: 'Old side' }];
	for (const t of texts) keep(PR, placeOf(t), t, s);
	keep(PR, OVERALL, { ...line, body: 'All in all' }, s);
	assert.deepEqual(Object.values(typedIn(PR, s)).map((t) => t.body), ['Half a tho', 'A reply', 'An edit', 'Old side', 'All in all']);
	// Another pull request, and two local reviews, have their own.
	assert.deepEqual(typedIn({ ...PR, index: 2 }, s), {});
	const local = (mode: string) => ({ owner: '', repo: '', index: 0, local: { path: '/a', mode, base: '' } });
	keep(local('all'), placeOf(line), line, s);
	assert.deepEqual(typedIn(local('staged'), s), {});

	// Typed on, it is the last one; widened, it is the same one.
	keep(PR, placeOf(line), { ...line, body: 'Half a thought' }, s);
	assert.equal(Object.values(typedIn(PR, s)).at(-1)?.body, 'Half a thought');
	assert.equal(placeOf({ ...line, line: 5, startLine: 2, begun: 3 }), placeOf(line));

	for (const t of texts) keep(PR, placeOf(t), undefined, s);
	keep(PR, OVERALL, { ...line, body: ' \n' }, s);
	assert.deepEqual([...s.held.keys()].length, 1, 'only the local review’s is left');
});

void test('a storage that is damaged, full or blocked stops nothing, and the text is in no log', (t) => {
	const log = t.mock.method(console, 'error', () => {});
	const s = storage(true);
	keep(PR, placeOf(line), line, s);
	assert.equal(log.mock.callCount(), 1);
	assert.doesNotMatch(JSON.stringify(log.mock.calls[0].arguments), /Half a tho/);
	const damaged = storage();
	keep(PR, placeOf(line), line, damaged);
	for (const k of damaged.held.keys()) damaged.held.set(k, '{"half');
	assert.deepEqual(typedIn(PR, damaged), {});
});

void test('an edit whose comment changed elsewhere keeps both texts, or takes the new one when nothing was typed', () => {
	const draft = { id: 'd1', body: 'First', line: 3, startLine: 0 };
	const open = { ...line, draft: 'd1', was: 'First', body: 'First' };
	const mine = { ...open, body: 'Mine' };
	const there = [{ ...draft, body: 'Theirs', line: 4, startLine: 3 }];
	assert.equal(settled(mine, [draft]), mine, 'nothing changed');
	assert.equal(settled(line, there), line, 'a new comment has no other text');

	const both = settled(mine, there);
	assert.deepEqual([both?.body, both?.elsewhere], ['Mine', 'Theirs']);
	assert.equal(settled(both!, there), both);
	assert.equal(settled(both!, [draft])?.elsewhere, undefined, 'and back');
	assert.deepEqual(settled(open, there), { ...open, body: 'Theirs', was: 'Theirs', line: 4, startLine: 3, elsewhere: undefined });

	// Sent or deleted there.
	assert.equal(settled(open, []), undefined);
	const fresh = settled(mine, []);
	assert.deepEqual([fresh?.body, fresh?.draft, fresh?.gone], ['Mine', undefined, 'd1']);
	// Not where another text on its line, or on its thread, may be waiting.
	assert.notEqual(placeOf(fresh!), placeOf(line));
	const answer = { ...line, replyTo: 't1' };
	assert.notEqual(placeOf(settled({ ...mine, replyTo: 't1' }, [])!), placeOf(answer));
});
