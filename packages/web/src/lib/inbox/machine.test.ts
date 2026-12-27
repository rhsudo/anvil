import assert from 'node:assert/strict';
import { test } from 'node:test';
import { ConnectError } from '@connectrpc/connect';
import { createActor } from 'xstate';
import { draftOf, errorOf, inboxMachine, openOf, type Draft } from './machine.ts';

const flush = () => new Promise((r) => setImmediate(r));

/** The machine on thread `t1`, with `draft` typed. */
function writing(draft: Partial<Draft>) {
	const actor = createActor(inboxMachine, { input: {} }).start();
	actor.send({ type: 'OPEN', open: { kind: 'thread', id: 't1' }, tags: ['starter'] });
	actor.send({ type: 'WRITE', draft });
	const now = () => actor.getSnapshot();
	return { actor, now, draft: () => draftOf(now().context), error: () => errorOf(now()), open: (id: string) => actor.send({ type: 'OPEN', open: { kind: 'thread', id }, tags: [`starter of ${id}`] }) };
}

/** A call the test ends itself. */
function held() {
	let end = { resolve: () => {}, reject: (() => {}) as (why: Error) => void };
	const call = () => new Promise<void>((resolve, reject) => (end = { resolve, reject }));
	return { call, end: () => end };
}

void test('the address says what is open', () => {
	const open = (query: string) => openOf(new URLSearchParams(query));
	assert.deepEqual(open(''), { kind: 'nothing', id: '' });
	assert.deepEqual(open('thread=a%20b'), { kind: 'thread', id: 'a b' });
	assert.deepEqual(open('new'), { kind: 'new', id: '' });
	assert.deepEqual(open('proposal=s1'), { kind: 'proposal', id: 's1' });
	assert.deepEqual(open('step=g1%201.2'), { kind: 'step', id: 'g1 1.2' });
	assert.deepEqual(open('ci=o%2Fr%3Amain'), { kind: 'ci', id: 'o/r:main' });
	assert.deepEqual(open('thread='), { kind: 'nothing', id: '' }, 'a link with no id opens nothing');
});

void test('a failed call keeps everything typed, with its reason, and the next one can go', async () => {
	const { actor, now, draft } = writing({ body: 'Hi', tags: ['s2'] });
	actor.send({ type: 'CALL', call: () => Promise.reject(new ConnectError('Anvil is away')), then: { body: '', tags: [] } });
	assert.ok(now().matches({ call: 'calling' }));
	await flush();
	assert.ok(now().matches({ open: 'thread', call: 'failed' }));
	assert.equal(now().context.error, 'Anvil is away');
	assert.equal(draft().body, 'Hi');
	assert.deepEqual(draft().tags, ['s2']);

	actor.send({ type: 'CALL', call: () => Promise.resolve(), then: { body: '', tags: ['starter'] } });
	await flush();
	assert.ok(now().matches({ call: 'idle' }));
	assert.equal(draft().body, '');
	assert.deepEqual(draft().tags, ['starter']);
});

void test('a sent message empties only what was sent: what was typed meanwhile stays', async () => {
	const { actor, draft } = writing({ body: 'First', note: 'Looked' });
	const { call, end } = held();
	actor.send({ type: 'CALL', call, then: { body: '', tags: [] } });
	await flush();
	actor.send({ type: 'WRITE', draft: { body: 'First, and second' } });
	end().resolve();
	await flush();
	assert.equal(draft().body, 'First, and second');
	assert.deepEqual(draft().tags, [], 'its tags were not touched since');
	assert.equal(draft().note, 'Looked', 'not part of the message');
});

void test('one call at a time: a second one is not made while the first is on its way', async () => {
	const { actor, now } = writing({ body: 'Hi' });
	const { call, end } = held();
	actor.send({ type: 'CALL', call });
	await flush();
	let second = 0;
	actor.send({ type: 'CALL', call: () => Promise.resolve(second++) });
	end().resolve();
	await flush();
	assert.ok(now().matches({ call: 'idle' }));
	assert.equal(second, 0);
});

void test('a half-written text stays with what it was written for, with its tags', () => {
	const { actor, draft, open } = writing({ body: 'Half a reply', tags: ['s2'] });
	open('t2');
	assert.equal(draft().body, '');
	assert.deepEqual(draft().tags, ['starter of t2']);
	open('t1');
	assert.equal(draft().body, 'Half a reply');
	assert.deepEqual(draft().tags, ['s2']);
	// With no text, the thread's own tag again.
	actor.send({ type: 'WRITE', draft: { body: '' } });
	open('t1');
	assert.deepEqual(draft().tags, ['starter of t1']);
});

void test('a call ends where it was made: another thread opened meanwhile is neither emptied nor marked', async () => {
	for (const typed of ['body', 'note'] as const) {
		const { actor, draft, error, open } = writing({ [typed]: 'For the first' });
		const send = () => {
			const { call, end } = held();
			actor.send({ type: 'CALL', call, then: { [typed]: '', tags: [] } });
			open('t2');
			// The very same words: they are still the second one's.
			actor.send({ type: 'WRITE', draft: { [typed]: 'For the first' } });
			return end;
		};

		let end = send();
		await flush();
		end().reject(new Error('late'));
		await flush();
		assert.equal(error(), '');
		assert.equal(draft()[typed], 'For the first');
		open('t1');
		assert.equal(error(), 'late');
		assert.equal(draft()[typed], 'For the first');
		actor.send({ type: 'OPEN', open: { kind: 'nothing', id: '' }, tags: [] });
		assert.equal(error(), 'late', 'the list says it too');

		open('t1');
		end = send();
		await flush();
		end().resolve();
		await flush();
		assert.equal(draft()[typed], 'For the first');
		open('t1');
		assert.equal(error(), '');
		assert.equal(draft()[typed], '');
	}
});
