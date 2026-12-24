import { test } from 'node:test';
import assert from 'node:assert/strict';
import { distanceOf, queued } from './structureQueue.ts';

/** Requests answered by hand: which were sent, in order, and how to end each. */
function line() {
	const sent: string[] = [];
	const ends: Record<string, { ok: () => void; fail: () => void }> = {};
	const ask = (name: string, distance: () => number = () => 1) =>
		queued(
			() =>
				new Promise<string>((resolve, reject) => {
					sent.push(name);
					ends[name] = { ok: () => resolve(name), fail: () => reject(new Error(name)) };
				}),
			distance
		);
	return { sent, ends, ask };
}
const settled = () => new Promise((r) => setTimeout(r));

void test('two run at once, and every request left in the line is sent, equals in order', async () => {
	const { sent, ends, ask } = line();
	const answers = ['a', 'b', 'c', 'd'].map((n) => ask(n).answer);
	await settled();
	assert.deepEqual(sent, ['a', 'b']);
	ends.a.ok();
	await settled();
	assert.deepEqual(sent, ['a', 'b', 'c']);
	ends.b.ok();
	ends.c.ok();
	await settled();
	ends.d.ok();
	assert.deepEqual(await Promise.all(answers), ['a', 'b', 'c', 'd']);
});

void test('a request replaced while it waits is never sent', async () => {
	const { sent, ends, ask } = line();
	ask('a');
	ask('b');
	const old = ask('old');
	ask('new');
	old.drop();
	await settled();
	ends.a.ok();
	ends.b.ok();
	await settled();
	assert.deepEqual(sent, ['a', 'b', 'new']);
	ends.new.ok();
	await settled();
});

void test('the nearest goes first, as near as it is when a place frees, not when it joined', async () => {
	const { sent, ends, ask } = line();
	const distance: Record<string, number> = { top: 0, hidden: 2, bottom: 1 };
	ask('a');
	ask('b');
	for (const n of ['hidden', 'top', 'bottom']) ask(n, () => distance[n]);
	await settled();
	// The reader scrolls down while they wait.
	distance.top = 1;
	distance.bottom = 0;
	ends.a.ok();
	await settled();
	assert.deepEqual(sent, ['a', 'b', 'bottom']);
	ends.b.ok();
	await settled();
	assert.deepEqual(sent.slice(3), ['top']);
	ends.bottom.ok();
	await settled();
	assert.deepEqual(sent.slice(4), ['hidden']);
	ends.top.ok();
	ends.hidden.ok();
	await settled();
});

void test('a failed request frees its place, one that throws at once too', async () => {
	const { sent, ends, ask } = line();
	const a = ask('a').answer;
	const thrown = queued(
		() => {
			throw new Error('at once');
		},
		() => 1
	).answer;
	const c = ask('c').answer;
	await assert.rejects(thrown, /at once/);
	await settled();
	assert.deepEqual(sent, ['a', 'c']);
	ask('d');
	ends.a.fail();
	await assert.rejects(a, /a/);
	await settled();
	assert.deepEqual(sent, ['a', 'c', 'd']);
	ends.c.ok();
	ends.d.ok();
	await c;
});

void test('on screen is inside the box the diffs scroll in, not only inside the window', () => {
	const at = (top: number, bottom: number, parentElement: unknown, overflowY = 'visible', offsetParent: unknown = {}) =>
		({ getBoundingClientRect: () => ({ top, bottom }), parentElement, overflowY, offsetParent }) as unknown as HTMLElement;
	const globals = globalThis as unknown as Record<string, unknown>;
	globals.innerHeight = 900;
	globals.getComputedStyle = (el: unknown) => el;
	try {
		// The page's header takes the first 200px.
		const scroller = at(200, 900, null, 'auto');
		const file = (top: number, bottom: number) => at(top, bottom, at(top, bottom, scroller, 'clip'));
		assert.equal(distanceOf(file(300, 500)), 0);
		assert.equal(distanceOf(file(50, 250)), 0, 'partly in view');
		assert.equal(distanceOf(file(50, 150)), 1, 'scrolled out under the header');
		assert.equal(distanceOf(file(1000, 1200)), 1);
		assert.equal(distanceOf(at(300, 500, scroller, 'visible', null)), 2, 'in a hidden tab');
		assert.equal(distanceOf(undefined), 2);
		assert.equal(distanceOf(at(50, 150, null)), 0, 'no box of its own: the window');
	} finally {
		delete globals.innerHeight;
		delete globals.getComputedStyle;
	}
});
