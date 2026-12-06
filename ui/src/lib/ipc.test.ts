import { test } from 'node:test';
import assert from 'node:assert/strict';
import { inTauri, makeIpcFetch, type Message } from './ipc.ts';

/** A stand-in for Tauri: records each invoke, and keeps the last Channel so a test can send frames on it. */
function fake() {
	const calls: { cmd: string; args: Record<string, unknown> }[] = [];
	const channels: { onmessage: (m: Message) => void }[] = [];
	class FakeChannel {
		onmessage: (m: Message) => void = () => {};
		constructor() {
			channels.push(this);
		}
	}
	const ipcFetch = makeIpcFetch((cmd, args) => {
		calls.push({ cmd, args });
		return Promise.resolve();
	}, FakeChannel);
	const send = (m: Message) => channels.at(-1)?.onmessage(m);
	const bytes = (s: string) => new TextEncoder().encode(s).buffer;
	return { calls, ipcFetch, send, bytes };
}

const head = { head: { status: 200, headers: [['content-type', 'application/json']] as [string, string][] } };

void test('the request goes to rpc_fetch, and the response is the head plus the chunks in order', async () => {
	const { calls, ipcFetch, send, bytes } = fake();
	const pending = ipcFetch('/api/anvil.v1.SettingsService/GetSettings?x=1', {
		method: 'POST',
		headers: { 'content-type': 'application/json' },
		body: new TextEncoder().encode('{}')
	});
	await new Promise((r) => setTimeout(r));
	const request = calls[0].args.request as Record<string, unknown>;
	assert.equal(calls[0].cmd, 'rpc_fetch');
	assert.equal(request.path, '/api/anvil.v1.SettingsService/GetSettings?x=1');
	assert.equal(request.method, 'POST');
	assert.deepEqual(request.headers, [['content-type', 'application/json']]);
	assert.deepEqual(request.body, [123, 125]);
	send(head);
	send(bytes('{"a":'));
	send(bytes('1}'));
	send({ end: true });
	const response = await pending;
	assert.equal(response.status, 200);
	assert.equal(response.headers.get('content-type'), 'application/json');
	assert.equal(await response.text(), '{"a":1}');
});

void test('an error before the head fails the fetch; after it, the body', async () => {
	const before = fake();
	const refused = before.ipcFetch('/mcp', { method: 'POST' });
	await new Promise((r) => setTimeout(r));
	before.send({ error: '/mcp is not served to the app' });
	await assert.rejects(refused, /not served/);

	const after = fake();
	const pending = after.ipcFetch('/api/x', { method: 'POST' });
	await new Promise((r) => setTimeout(r));
	after.send(head);
	const response = await pending;
	after.send({ error: 'the body failed' });
	await assert.rejects(response.text(), /the body failed/);
});

void test('aborting cancels the call in the app with its id', async () => {
	const { calls, ipcFetch, send } = fake();
	ipcFetch('/api/a', { method: 'POST' }).catch(() => undefined);
	const abort = new AbortController();
	const pending = ipcFetch('/api/b', { method: 'POST', signal: abort.signal });
	await new Promise((r) => setTimeout(r));
	send(head);
	const response = await pending;
	abort.abort();
	assert.deepEqual(calls.at(-1), { cmd: 'rpc_cancel', args: { id: 1 } });
	await assert.rejects(response.text());
});

void test('only the app has Tauri: a browser tab keeps its own fetch', () => {
	const g = globalThis as { window?: object };
	assert.equal(inTauri(), false);
	g.window = {};
	assert.equal(inTauri(), false);
	g.window = { __TAURI_INTERNALS__: {} };
	assert.equal(inTauri(), true);
	delete g.window;
});
