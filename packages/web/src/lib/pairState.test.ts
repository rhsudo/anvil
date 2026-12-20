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

type Calls = { watch: string[]; ask: unknown[]; stop: unknown[]; archive: string[] };
type FakeClient = PairClient & { calls: Calls };
type Watch = (path: string, n: number) => Iterable<Snapshot> | AsyncIterable<Snapshot>;

function fakeClient(watch: Watch, overrides: Record<string, unknown> = {}): FakeClient {
	const calls: Calls = { watch: [], ask: [], stop: [], archive: [] };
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
		searchArchive(req: { query: string }) {
			calls.archive.push(req.query);
			return Promise.resolve({ hits: [] });
		}
	};
	Object.assign(client, overrides);
	return client as unknown as FakeClient;
}

const idleWatch: Watch = function* () {
	yield snap([]);
};

async function until(ok: () => boolean, what: string) {
	const end = Date.now() + 2000;
	while (!ok()) {
		if (Date.now() > end) throw new Error(`timed out waiting for ${what}`);
		await new Promise((r) => setTimeout(r, 2));
	}
}

void test('watchPair replaces turns/running/error from snapshots and reconnects after the stream ends', async () => {
	state.resetPairState();
	const history = [turn('r1', 1, 'hello'), turn('a1', 2, 'hi')];
	const running = [...history, turn('r2', 1, 'again'), turn('a2', 2, '', 2)];
	const client = fakeClient(function* (_path, n) {
		yield snap(n === 0 ? history : running, n === 1);
	});
	const abort = new AbortController();
	const done = state.watchPair('a', client, abort.signal, 25);
	try {
		await until(() => state.pairFor('a').turns.length === 2 && state.pairFor('a').loaded, 'history');
		await until(() => state.pairFor('a').turns.length === 4 && state.pairFor('a').running, 'second snapshot');
		const p = state.pairFor('a');
		assert.equal(p.loaded, true);
		assert.equal(p.streamError, '');
		assert.equal(p.error, '');
		assert.equal(p.turns[1].text, 'hi');
	} finally {
		abort.abort();
		await done;
	}
	assert.ok(client.calls.watch.length >= 2, 'reconnected after the clean stream end');
});

void test('two repositories keep separate state', async () => {
	state.resetPairState();
	const client = fakeClient(function* (path) {
		yield snap([turn(path, 1, `answer for ${path}`)]);
	});
	const a = new AbortController();
	const b = new AbortController();
	const wa = state.watchPair('repo/a', client, a.signal, 25);
	const wb = state.watchPair('repo/b', client, b.signal, 25);
	try {
		await until(() => state.pairFor('repo/a').loaded && state.pairFor('repo/b').loaded, 'both repos');
		assert.equal(state.pairFor('repo/a').turns[0].text, 'answer for repo/a');
		assert.equal(state.pairFor('repo/b').turns[0].text, 'answer for repo/b');
	} finally {
		a.abort();
		b.abort();
		await Promise.all([wa, wb]);
	}
});

void test('a stream error sets streamError and reconnects; a later snapshot clears it', async () => {
	state.resetPairState();
	let attempts = 0;
	const client = fakeClient(function* (path) {
		attempts++;
		if (attempts === 1) throw Object.assign(new Error('offline'), { rawMessage: 'connection refused' });
		yield snap([turn(path, 1, 'back')]);
	});
	const abort = new AbortController();
	const done = state.watchPair('r', client, abort.signal, 25);
	try {
		await until(() => state.pairFor('r').streamError === 'connection refused', 'streamError');
		await until(() => state.pairFor('r').loaded && state.pairFor('r').streamError === '', 'recovery');
		assert.equal(state.pairFor('r').turns[0].text, 'back');
	} finally {
		abort.abort();
		await done;
	}
});

void test('an abort ends watchPair without another request', async () => {
	state.resetPairState();
	const client = fakeClient(function* () {
		yield snap([]);
	});
	const abort = new AbortController();
	const done = state.watchPair('r', client, abort.signal, 25);
	await until(() => state.pairFor('r').loaded, 'first snapshot');
	abort.abort();
	await done;
	const count = client.calls.watch.length;
	await new Promise((r) => setTimeout(r, 10));
	assert.equal(client.calls.watch.length, count);
});

void test('askPair passes attachments and records refusals in actionError', async () => {
	state.resetPairState();
	const attachment = { path: 'src/a.rs', startLine: 1, endLine: 2, text: 'fn a() {}' } as unknown as Attachment;
	const ok = fakeClient(idleWatch);
	await state.askPair('repo', 'why?', [attachment], ok);
	assert.deepEqual(ok.calls.ask, [{ path: 'repo', text: 'why?', attachments: [attachment] }]);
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

void test('searchPairArchive stores hits, clears for a blank query and keeps errors', async () => {
	state.resetPairState();
	const hit = { path: '/work/a', turnId: 't1', snippet: 'a [match] here', createdMs: 1 };
	const client = fakeClient(idleWatch);
	client.searchArchive = (req) => {
		client.calls.archive.push(req.query ?? '');
		return Promise.resolve({ hits: [hit] } as never);
	};
	await state.searchPairArchive('  match  ', client);
	assert.deepEqual(client.calls.archive, ['match']);
	assert.deepEqual(state.pairState.archive.hits, [hit]);
	assert.equal(state.pairState.archive.query, 'match');
	assert.equal(state.pairState.archive.searched, true);
	assert.equal(state.pairState.archive.loading, false);

	await state.searchPairArchive('   ', client);
	assert.deepEqual(state.pairState.archive.hits, []);
	assert.equal(state.pairState.archive.searched, false);
	assert.equal(client.calls.archive.length, 1, 'blank query made no call');

	const fail = fakeClient(idleWatch, {
		searchArchive() {
			return Promise.reject(new Error('archive unavailable'));
		}
	});
	await state.searchPairArchive('oops', fail);
	assert.deepEqual(state.pairState.archive.hits, []);
	assert.equal(state.pairState.archive.error, 'archive unavailable');
	assert.equal(state.pairState.archive.loading, false);
});

void test('focusTurn sets the target and resetPairState clears it with the conversations', async () => {
	state.resetPairState();
	state.focusTurn('/work/a', 'turn-7');
	assert.deepEqual(state.pairState.focus, { repo: '/work/a', turnId: 'turn-7' });

	const client = fakeClient(function* () {
		yield snap([turn('r1', 1, 'kept')]);
	});
	const abort = new AbortController();
	const done = state.watchPair('/work/a', client, abort.signal, 25);
	await until(() => state.pairFor('/work/a').loaded, 'loaded');
	abort.abort();
	await done;

	state.resetPairState();
	assert.equal(state.pairState.focus, null);
	assert.deepEqual(state.pairState.repos, {});
	assert.deepEqual(state.pairFor('/work/a').turns, []);

	// Re-watching after a reset/reload loads the saved conversation from the server's history again.
	const again = fakeClient(function* () {
		yield snap([turn('r1', 1, 'kept')]);
	});
	const abort2 = new AbortController();
	const done2 = state.watchPair('/work/a', again, abort2.signal, 25);
	await until(() => state.pairFor('/work/a').loaded, 'reloaded');
	assert.equal(state.pairFor('/work/a').turns[0].text, 'kept');
	abort2.abort();
	await done2;
});
