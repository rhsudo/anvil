import assert from 'node:assert/strict';
import { test, type TestContext } from 'node:test';
import { ConnectError, createClient } from '@connectrpc/connect';
import { createConnectTransport } from '@connectrpc/connect-web';
import { HealthService } from '../client/anvil/v1/health_pb.ts';
import { makeStreamFetch, watchAgain } from './streams.ts';

/** Anvil as a tab sees it: the sockets it opened, and what it asked over HTTP. `stop` leaves its streams, as each test's end does. */
function anvil(t: TestContext) {
	const stop = new AbortController();
	t.after(() => stop.abort());
	const sockets: FakeSocket[] = [];
	const http: string[] = [];
	class FakeSocket {
		sent: Uint8Array[] = [];
		closed = false;
		onopen: (() => void) | null = null;
		onclose: (() => void) | null = null;
		onmessage: ((e: { data: ArrayBuffer | string }) => void) | null = null;
		readonly url: string;
		constructor(url: string) {
			this.url = url;
			sockets.push(this);
		}
		send = (data: Uint8Array) => void this.sent.push(data);
		close = () => void (this.closed = true);
		say = (frame: object) => this.onmessage?.({ data: JSON.stringify(frame) });
		tick(n: number) {
			const json = new TextEncoder().encode(JSON.stringify({ tick: String(n) }));
			const bytes = new Uint8Array(5 + json.length);
			new DataView(bytes.buffer).setUint32(1, json.length);
			bytes.set(json, 5);
			this.onmessage?.({ data: bytes.buffer });
		}
		answer(n: number) {
			this.onopen?.();
			this.say({ head: { status: 200, headers: [['content-type', 'application/connect+json']] } });
			this.tick(n);
		}
	}
	const plain = ((url: string) => {
		http.push(url);
		return url.endsWith('/Check') ? Promise.resolve(Response.json({ status: 'ok' })) : Promise.reject(new TypeError('Failed to fetch'));
	}) as typeof fetch;
	const transport = createConnectTransport({
		baseUrl: 'http://anvil/api',
		fetch: makeStreamFetch(plain, FakeSocket as unknown as new (url: string) => WebSocket),
		interceptors: [watchAgain]
	});
	return { sockets, http, stop, health: createClient(HealthService, transport) };
}

/** Lets what is under way run; timers may be mocked. */
const settle = async () => {
	for (let i = 0; i < 20; i++) await new Promise((r) => setImmediate(r));
};

/** Follows the ticks: what came, and the error it ended with. */
function follow({ health, stop }: ReturnType<typeof anvil>) {
	const got: { ticks: number[]; error?: string } = { ticks: [] };
	void (async () => {
		try {
			for await (const e of health.watch({}, { signal: stop.signal })) got.ticks.push(Number(e.tick));
		} catch (e) {
			got.error = ConnectError.from(e).rawMessage;
		}
	})();
	return got;
}

void test('a stream goes over a socket of its own; a call stays on HTTP', async (t) => {
	const tab = anvil(t);
	const { sockets, http, health } = tab;
	const got = follow(tab);
	await settle();
	assert.equal(sockets[0].url, '/stream/anvil.v1.HealthService/Watch');
	sockets[0].answer(1);
	sockets[0].tick(2);
	await settle();
	assert.deepEqual([...sockets[0].sent[0]], [0, 0, 0, 0, 2, 123, 125]);
	assert.deepEqual(got.ticks, [1, 2]);
	assert.deepEqual(http, []);

	assert.equal((await health.check({})).status, 'ok');
	assert.equal(sockets.length, 1);
	assert.deepEqual(http, ['http://anvil/api/anvil.v1.HealthService/Check']);
});

void test('leaving a stream closes its socket, and nothing watches again', async (t) => {
	const tab = anvil(t);
	const { sockets, stop } = tab;
	follow(tab);
	await settle();
	sockets[0].answer(1);
	await settle();
	stop.abort();
	await settle();
	assert.equal(sockets[0].closed, true);
	assert.equal(sockets.length, 1);
});

void test('a socket refused before it answers falls back to HTTP, whose refusal leads to the password page', async (t) => {
	const tab = anvil(t);
	const { sockets, http } = tab;
	const got = follow(tab);
	await settle();
	sockets[0].onclose?.();
	await settle();
	assert.deepEqual(http, ['http://anvil/api/anvil.v1.HealthService/Watch']);
	assert.equal(got.error, 'Failed to fetch');
});

void test('a lost stream is watched again and goes on; with Anvil gone it fails', async (t) => {
	const tab = anvil(t);
	const { sockets } = tab;
	const got = follow(tab);
	await settle();
	sockets[0].answer(1);
	await settle();
	sockets[0].onclose?.();
	await settle();
	assert.equal(sockets.length, 2);
	assert.equal(sockets[1].url, sockets[0].url);
	sockets[1].answer(7);
	await settle();
	assert.deepEqual(got.ticks, [1, 7]);
	assert.equal(got.error, undefined);

	sockets[1].onclose?.();
	await settle();
	sockets[2].onclose?.();
	await settle();
	assert.equal(got.error, 'Failed to fetch');
	assert.equal(sockets.length, 3);
});

void test("a page that wakes to a connection that died without a word watches again; one Anvil speaks on is kept", async (t: TestContext) => {
	t.mock.timers.enable({ apis: ['setInterval', 'Date'] });
	const tab = anvil(t);
	const { sockets } = tab;
	const got = follow(tab);
	await settle();
	sockets[0].answer(1);
	for (let i = 0; i < 6; i++) {
		t.mock.timers.tick(5000);
		sockets[0].say({ alive: true });
	}
	await settle();
	assert.equal(sockets.length, 1);

	// Asleep: no timer ran and nothing came. The first look after it finds out.
	t.mock.timers.setTime(Date.now() + 600_000);
	t.mock.timers.tick(5000);
	await settle();
	assert.equal(sockets[0].closed, true);
	assert.equal(sockets.length, 2);
	sockets[1].answer(9);
	await settle();
	assert.deepEqual(got.ticks, [1, 9]);
	assert.equal(got.error, undefined);
});
