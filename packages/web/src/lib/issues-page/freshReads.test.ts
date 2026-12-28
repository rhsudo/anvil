import assert from 'node:assert/strict';
import { test, type TestContext } from 'node:test';
import { freshReads, sessionMoves } from './freshReads.ts';

/** The reads of a page, each one running until `finish`. */
function reads(t: TestContext) {
	t.mock.timers.enable({ apis: ['Date', 'setInterval'], now: 10_000 });
	const document = Object.assign(new EventTarget(), { visibilityState: 'visible' });
	const page = Object.assign(new EventTarget(), { document }) as unknown as NonNullable<Parameters<typeof freshReads>[1]>;
	const ends: (() => void)[] = [];
	const fresh = freshReads(() => new Promise<void>((end) => ends.push(end)), page);
	t.after(fresh.stop);
	return {
		...fresh,
		count: () => ends.length,
		finish: async () => {
			ends.at(-1)?.();
			await new Promise((r) => setImmediate(r));
		},
		show: (visibilityState: string) => {
			document.visibilityState = visibilityState;
			document.dispatchEvent(new Event('visibilitychange'));
		}
	};
}

void test('a session that starts, stops or leaves asks for a read; a new title does not', () => {
	const at = sessionMoves([{ id: 'a', running: true }]);
	assert.notEqual(sessionMoves([{ id: 'a', running: true }, { id: 'b', running: true }]), at);
	assert.notEqual(sessionMoves([{ id: 'a', running: false }]), at);
	assert.notEqual(sessionMoves([]), at);
	assert.equal(sessionMoves([{ id: 'a', running: true, title: 'new' } as { id: string; running: boolean }]), at);
});

void test('a change reads at once', (t) => {
	const r = reads(t);
	r.again();
	assert.equal(r.count(), 1);
});

void test('the page reads as it comes back into view', (t) => {
	const r = reads(t);
	r.show('hidden');
	assert.equal(r.count(), 0);
	r.show('visible');
	assert.equal(r.count(), 1);
});

void test('the page reads every 30 seconds while it is in view', async (t) => {
	const r = reads(t);
	t.mock.timers.tick(29_999);
	assert.equal(r.count(), 0);
	t.mock.timers.tick(1);
	assert.equal(r.count(), 1);
	await r.finish();
	t.mock.timers.tick(30_000);
	assert.equal(r.count(), 2);
});

void test('a hidden page never reads by itself', (t) => {
	const r = reads(t);
	r.show('hidden');
	t.mock.timers.tick(90_000);
	r.again();
	assert.equal(r.count(), 0);
});

void test('no read starts while one runs: the timer waits for its next turn, and a change is read after it', async (t) => {
	const r = reads(t);
	r.again();
	t.mock.timers.tick(60_000);
	assert.equal(r.count(), 1);
	await r.finish();
	assert.equal(r.count(), 1, 'the timer asked for nothing');
	r.again();
	r.again();
	r.again();
	assert.equal(r.count(), 2);
	await r.finish();
	assert.equal(r.count(), 3, 'both changes in one read');
	await r.finish();
	assert.equal(r.count(), 3);
});

void test("the reader's own change is read after the read that runs, hidden or not", async (t) => {
	const r = reads(t);
	r.again();
	let done = false;
	void r.own().then(() => (done = true));
	assert.equal(r.count(), 1);
	r.show('hidden');
	await r.finish();
	assert.equal(r.count(), 2);
	assert.equal(done, false);
	await r.finish();
	assert.equal(done, true);
});

void test('a page that was left reads no more', async (t) => {
	const r = reads(t);
	r.again();
	r.again();
	r.stop();
	await r.finish();
	t.mock.timers.tick(60_000);
	r.show('visible');
	assert.equal(r.count(), 1);
});
