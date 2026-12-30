import assert from 'node:assert/strict';
import { test } from 'node:test';
import { press } from './press.ts';

/** What `press` uses of an element. */
function element() {
	const attributes = new Map<string, string>();
	return { dataset: {} as Record<string, string>, attributes, setAttribute: (k: string, v: string) => attributes.set(k, v), removeAttribute: (k: string) => attributes.delete(k) };
}
const event = (type: string, currentTarget: object, more: object = {}) => ({ type, currentTarget, preventDefault() {}, ...more }) as unknown as Event;
const busy = (e: ReturnType<typeof element>) => 'working' in e.dataset && e.attributes.get('aria-busy') === 'true' && e.attributes.get('aria-disabled') === 'true';
const idle = (e: ReturnType<typeof element>) => !('working' in e.dataset) && !e.attributes.size;

void test('two presses run one action, and the button works again after it', async () => {
	const button = element();
	let runs = 0;
	let end!: () => void;
	const pressed = press(() => (runs++, new Promise<void>((r) => (end = r))));
	const first = pressed(event('click', button));
	assert.ok(busy(button));
	await pressed(event('click', button));
	// The page draws the handler again: the state is the button's.
	await press(() => Promise.resolve(runs++))(event('click', button));
	assert.equal(runs, 1);
	end();
	await first;
	assert.ok(idle(button));
	void pressed(event('click', button));
	assert.equal(runs, 2);
});

void test('a failed action gives the button back', async () => {
	const button = element();
	await assert.rejects(press(() => Promise.reject(new Error('no')))(event('click', button)), /no/);
	assert.ok(idle(button));
});

void test("a form's submit button spins, not the form, and the page isn't left", async () => {
	const [form, submitter] = [element(), element()];
	let runs = 0;
	let stopped = 0;
	let end!: () => void;
	const send = press(() => (runs++, new Promise<void>((r) => (end = r))));
	const sent = () => send(event('submit', form, { submitter, preventDefault: () => stopped++ }));
	const first = sent();
	assert.ok(busy(submitter));
	assert.equal(form.attributes.size, 0);
	await sent();
	assert.deepEqual([runs, stopped], [1, 2]);
	end();
	await first;
	assert.ok(idle(submitter) && idle(form));
});
