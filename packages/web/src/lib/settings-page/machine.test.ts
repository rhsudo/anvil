import assert from 'node:assert/strict';
import { test } from 'node:test';
import { createActor } from 'xstate';
import { settingMachine, type Answer } from './machine.ts';

const flush = () => new Promise((r) => setImmediate(r));

/** A setting stored as `value`; the test answers each save itself. */
function setting(value: unknown, picked = false) {
	const sent: { value: unknown; was: unknown; answer: (a: Answer) => Promise<unknown>; fail: (why: string) => Promise<unknown> }[] = [];
	const actor = createActor(settingMachine, {
		input: {
			value: '',
			picked,
			send: (value, was) =>
				new Promise((resolve, reject) =>
					sent.push({ value, was, answer: (a) => (resolve(a), flush()), fail: (why) => (reject(new Error(why)), flush()) })
				)
		}
	}).start();
	actor.send({ type: 'LOAD', value });
	const type = (value: unknown) => actor.send({ type: 'EDIT', value });
	const commit = () => actor.send({ type: 'COMMIT' });
	const now = () => {
		const { value: state, context } = actor.getSnapshot();
		return { state, value: context.value, stored: context.stored, error: context.error };
	};
	return { sent, type, commit, now, reset: () => actor.send({ type: 'RESET' }), stop: () => actor.stop() };
}

void test('typing sends nothing; leaving the field sends it once, and only when it changed', async () => {
	const s = setting('a');
	s.commit();
	s.type('b');
	assert.equal(s.sent.length, 0);
	s.commit();
	s.commit();
	assert.deepEqual([s.sent.length, s.sent[0].value, s.sent[0].was], [1, 'b', 'a']);
	assert.equal(s.now().state, 'saving');
	// What the server keeps shows, and the second commit had nothing new to send.
	await s.sent[0].answer({ kind: 'saved', value: 'B' });
	assert.deepEqual(s.now(), { state: 'saved', value: 'B', stored: 'B', error: '' });
	assert.equal(s.sent.length, 1);
	s.stop();
});

void test('a refused text stays as typed with its reason; typed back, the reason goes', async () => {
	const s = setting('a');
	s.type('bad');
	s.commit();
	await s.sent[0].answer({ kind: 'refused', why: 'no good' });
	assert.deepEqual(s.now(), { state: 'refused', value: 'bad', stored: 'a', error: 'no good' });
	s.type('a');
	s.commit();
	assert.deepEqual(s.now(), { state: 'rest', value: 'a', stored: 'a', error: '' });
	assert.equal(s.sent.length, 1);
});

void test('a switch that fails goes back to what is stored', async () => {
	const s = setting(false, true);
	s.type(true);
	s.commit();
	assert.equal(s.now().value, true);
	await s.sent[0].fail('disk full');
	assert.equal(s.now().value, false);
	assert.match(s.now().error, /disk full/);
});

void test('changes made while a save runs go one after another, each over the last answer', async () => {
	const s = setting(['a']);
	s.type(['a', 'b']);
	s.commit();
	s.type(['a', 'b', 'c']);
	s.commit();
	assert.equal(s.sent.length, 1);
	await s.sent[0].answer({ kind: 'saved', value: ['a', 'b'] });
	assert.deepEqual([s.sent[1].value, s.sent[1].was], [['a', 'b', 'c'], ['a', 'b']]);
	await s.sent[1].answer({ kind: 'saved', value: ['a', 'b', 'c'] });
	assert.deepEqual(s.now().value, ['a', 'b', 'c']);
	s.stop();
});

void test('an answer never wipes what is being typed', async () => {
	const s = setting('a');
	s.type('b');
	s.commit();
	s.type('bc');
	await s.sent[0].answer({ kind: 'saved', value: 'b' });
	assert.deepEqual([s.now().value, s.now().stored, s.sent.length], ['bc', 'b', 1]);
	s.stop();
});

void test('changed elsewhere, the other value shows and nothing more is sent', async () => {
	const s = setting(['a']);
	s.type(['a', 'mine']);
	s.commit();
	s.type(['a', 'mine', 'too']);
	s.commit();
	await s.sent[0].answer({ kind: 'elsewhere', value: ['theirs'] });
	assert.deepEqual(s.now(), { state: 'elsewhere', value: ['theirs'], stored: ['theirs'], error: '' });
	assert.equal(s.sent.length, 1);
	s.type(['theirs', 'mine']);
	s.commit();
	assert.deepEqual(s.sent[1].was, ['theirs']);
});

void test('a change the reader took back shows what is stored', () => {
	const s = setting('a');
	s.type('b');
	s.reset();
	assert.deepEqual([s.now().value, s.sent.length], ['a', 0]);
});
