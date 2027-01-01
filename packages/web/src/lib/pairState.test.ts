// Pair's client store, run under `node --test` with a $state shim and a fake PairClient (no generated client or
// api.ts at runtime).
import assert from 'node:assert/strict';
import { test } from 'node:test';

(globalThis as { $state?: <T>(v: T) => T }).$state = (v) => v;

const state = await import('./pairState.svelte.ts');
type PairClient = import('./pairState.svelte.ts').PairClient;
type Turn = import('../client/anvil/v1/pair_pb.ts').PairTurn;
type Snapshot = import('../client/anvil/v1/pair_pb.ts').WatchPairResponse;
type Attachment = import('../client/anvil/v1/pair_pb.ts').PairAttachment;

const turn = (id: string, role: number, text: string, turnState = 1): Turn =>
	({
		id,
		role,
		text,
		state: turnState,
		attachments: [],
		sources: [],
		links: [],
		unsourced: false,
		createdMs: 1,
		updatedMs: 1
	}) as unknown as Turn;

const snap = (turns: Turn[], running = false, error = ''): Snapshot =>
	({ turns, running, error }) as unknown as Snapshot;

type Calls = { watch: string[]; ask: unknown[]; stop: unknown[]; open: unknown[]; clear: unknown[] };
type FakeClient = PairClient & { calls: Calls };
type Watch = (path: string, n: number) => Iterable<Snapshot> | AsyncIterable<Snapshot>;

function fakeClient(watch: Watch, overrides: Record<string, unknown> = {}): FakeClient {
	const calls: Calls = { watch: [], ask: [], stop: [], open: [], clear: [] };
	let watching = 0;
	const client: Record<string, unknown> = {
		calls,
		watchPair(req: { path: string }) {
			calls.watch.push(req.path);
			const n = watching++;
			return watch(req.path, n);
		},
		ask(req: unknown) {
			calls.ask.push(req);
			return Promise.resolve({});
		},
		stopPair(req: unknown) {
			calls.stop.push(req);
			return Promise.resolve({});
		},
		openPair(req: { model: string }) {
			calls.open.push(req);
			return Promise.resolve({ chatId: 'pair-1', model: req.model || 'local/fast' });
		},
		clearPair(req: unknown) {
			calls.clear.push(req);
			return Promise.resolve({});
		}
	};
	Object.assign(client, overrides);
	return client as unknown as FakeClient;
}

const idleWatch: Watch = function* () {
	yield snap([]);
};

void test('readPair takes one snapshot, closes the stream and keeps repositories apart', async () => {
	state.resetPairState();
	let closed = 0;
	const client = fakeClient(function* (path) {
		try {
			yield snap([turn(path, 1, `answer for ${path}`)], path === 'repo/b', path === 'repo/b' ? 'failed' : '');
			yield snap([]);
		} finally {
			closed++;
		}
	});
	assert.equal(await state.readPair('repo/a', client), false);
	assert.equal(await state.readPair('repo/b', client), true);
	assert.equal(closed, 2, 'each read closes its stream after the first snapshot');
	assert.equal(state.pairFor('repo/a').turns[0].text, 'answer for repo/a');
	assert.equal(state.pairFor('repo/a').loaded, true);
	assert.equal(state.pairFor('repo/b').running, true);
	assert.equal(state.pairFor('repo/b').error, 'failed');
});

void test('a failed read sets streamError and the next snapshot clears it', async () => {
	state.resetPairState();
	let attempts = 0;
	const client = fakeClient(function* (path) {
		attempts++;
		if (attempts === 1) throw Object.assign(new Error('offline'), { rawMessage: 'connection refused' });
		yield snap([turn(path, 1, 'back')]);
	});
	await state.readPair('r', client);
	assert.equal(state.pairFor('r').streamError, 'connection refused');
	await state.readPair('r', client);
	assert.equal(state.pairFor('r').streamError, '');
	assert.equal(state.pairFor('r').turns[0].text, 'back');
});

void test('settlePair reads until no answer runs, and stops after its tries', async () => {
	state.resetPairState();
	const client = fakeClient(function* (_path, n) {
		yield snap([turn('a1', 2, n < 2 ? '' : 'done', n < 2 ? 2 : 1)], n < 2);
	});
	await state.settlePair('r', client, undefined, 10, 1);
	assert.equal(client.calls.watch.length, 3);
	assert.equal(state.pairFor('r').running, false);
	assert.equal(state.pairFor('r').turns[0].text, 'done');

	const busy = fakeClient(function* () {
		yield snap([], true);
	});
	await state.settlePair('r', busy, undefined, 3, 1);
	assert.equal(busy.calls.watch.length, 3);
});

void test('followPair holds the stream until the answer ends, and asks again when it breaks', async () => {
	state.resetPairState();
	const client = fakeClient(function* (_path, n) {
		yield snap([turn('a1', 2, '', 2)], true);
		if (n === 0) throw new Error('connection refused');
		if (n === 1) return;
		yield snap([turn('a1', 2, 'half', 2)], true);
		yield snap([turn('a1', 2, 'done')]);
	});
	await state.followPair('r', client, new AbortController().signal, 1);
	assert.equal(client.calls.watch.length, 3, 'one stream from then on, not one per snapshot');
	assert.equal(state.pairFor('r').turns[0].text, 'done');
	assert.equal(state.pairFor('r').streamError, '');
});

void test('followPair goes on when the first read fails, and ends with its page', async () => {
	state.resetPairState();
	const gone = new AbortController();
	const client = fakeClient((_path, n) => {
		if (n === 2) gone.abort();
		throw new Error('offline');
	});
	await state.followPair('r', client, gone.signal, 1);
	assert.equal(client.calls.watch.length, 3);
});

void test('askPair passes attachments and records refusals in actionError', async () => {
	state.resetPairState();
	const attachment = { path: 'src/a.rs', startLine: 1, endLine: 2, text: 'fn a() {}' } as unknown as Attachment;
	const ok = fakeClient(idleWatch);
	await state.askPair('repo', 'why?', [attachment], ok);
	assert.deepEqual(ok.calls.ask, [{ path: 'repo', text: 'why?', attachments: [attachment], model: '' }]);
	assert.equal(state.pairFor('repo').asking, false);
	assert.equal(state.pairFor('repo').actionError, '');

	const fail = fakeClient(idleWatch, {
		ask() {
			return Promise.reject(new Error('Pair is already answering'));
		}
	});
	await state.askPair('repo', 'again', [], fail);
	assert.equal(state.pairFor('repo').actionError, 'Pair is already answering');
	assert.equal(state.pairFor('repo').asking, false);
});

void test('stopPair calls StopPair and records failures', async () => {
	state.resetPairState();
	const ok = fakeClient(idleWatch);
	await state.stopPair('repo', ok);
	assert.deepEqual(ok.calls.stop, [{ path: 'repo' }]);
	assert.equal(state.pairFor('repo').stopping, false);

	const fail = fakeClient(idleWatch, {
		stopPair() {
			return Promise.reject(new Error('stop refused'));
		}
	});
	await state.stopPair('repo', fail);
	assert.equal(state.pairFor('repo').actionError, 'stop refused');
});

void test('openPairChat returns the chat and model, and records a refusal', async () => {
	state.resetPairState();
	const ok = fakeClient(idleWatch);
	const opened = await state.openPairChat('repo', 'local/plain', ok);
	assert.deepEqual(opened, { chatId: 'pair-1', model: 'local/plain' });
	assert.deepEqual(ok.calls.open, [{ path: 'repo', model: 'local/plain' }]);

	const fail = fakeClient(idleWatch, {
		openPair() {
			return Promise.reject(new Error('Choose a model for Pair.'));
		}
	});
	assert.equal(await state.openPairChat('repo', '', fail), undefined);
	assert.equal(state.pairFor('repo').actionError, 'Choose a model for Pair.');
});

void test('clearPair calls ClearPair and records a refusal', async () => {
	state.resetPairState();
	const ok = fakeClient(idleWatch);
	assert.equal(await state.clearPair('repo', ok), true);
	assert.deepEqual(ok.calls.clear, [{ path: 'repo' }]);
	assert.equal(state.pairFor('repo').clearing, false);

	const fail = fakeClient(idleWatch, {
		clearPair() {
			return Promise.reject(new Error('stop it first'));
		}
	});
	assert.equal(await state.clearPair('repo', fail), false);
	assert.equal(state.pairFor('repo').actionError, 'stop it first');
	assert.equal(state.pairFor('repo').clearing, false);
});

void test('resetPairState clears the conversations, and a read loads them again', async () => {
	state.resetPairState();
	const client = fakeClient(function* () {
		yield snap([turn('r1', 1, 'kept')]);
	});
	await state.readPair('/work/a', client);
	assert.equal(state.pairFor('/work/a').loaded, true);

	state.resetPairState();
	assert.deepEqual(state.pairState.repos, {});
	assert.deepEqual(state.pairFor('/work/a').turns, []);

	await state.readPair('/work/a', client);
	assert.equal(state.pairFor('/work/a').turns[0].text, 'kept');
});
