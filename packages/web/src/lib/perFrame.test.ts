import assert from 'node:assert/strict';
import { beforeEach, test } from 'node:test';
import { perFrame } from './perFrame.ts';

let frames = new Map<number, () => void>();
let next = 1;
const frame = () => {
	const due = frames;
	frames = new Map();
	for (const f of due.values()) f();
};
beforeEach(() => {
	frames = new Map();
	Object.assign(globalThis, {
		requestAnimationFrame: (f: () => void) => (frames.set(next, f), next++),
		cancelAnimationFrame: (id: number) => frames.delete(id)
	});
});

void test('what arrives between two frames is handed over once, in order', () => {
	const taken: string[][] = [];
	const { push } = perFrame<string>((items) => taken.push(items));
	push('a');
	push('b');
	assert.deepEqual(taken, []);
	frame();
	push('c');
	frame();
	frame();
	assert.deepEqual(taken, [['a', 'b'], ['c']]);
});

void test('flush hands over what waits at once, and the frame has nothing left', () => {
	const taken: string[][] = [];
	const { push, flush } = perFrame<string>((items) => taken.push(items));
	push('a');
	flush();
	flush();
	frame();
	assert.deepEqual(taken, [['a']]);
});

void test('what waits from an old stream never lands on what follows: dropped, only later pieces arrive', () => {
	const taken: string[][] = [];
	const { push, drop } = perFrame<string>((items) => taken.push(items));
	push('old');
	drop();
	frame();
	assert.deepEqual(taken, []);
	push('old');
	drop();
	push('new');
	frame();
	assert.deepEqual(taken, [['new']]);
});
