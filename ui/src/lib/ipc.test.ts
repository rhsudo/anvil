import { test } from 'node:test';
import assert from 'node:assert/strict';
import { runInNewContext } from 'node:vm';
import { firstId, inTauri, IpcSocket, isBytes, makeIpcFetch, type Message } from './ipc.ts';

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
	// The second call's id: one after the first's.
	const first = (calls[0].args.request as { id: number }).id;
	assert.deepEqual(calls.at(-1), { cmd: 'rpc_cancel', args: { id: first + 1 } });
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

/** A stand-in for Tauri for a terminal view: the calls it got, and the view's Channel. */
function fakeView(kind: 'terminal' | 'workbench' = 'terminal') {
	const calls: { cmd: string; args: Record<string, unknown> }[] = [];
	const channels: { onmessage: (m: Message) => void }[] = [];
	class FakeChannel {
		onmessage: (m: Message) => void = () => {};
		constructor() {
			channels.push(this);
		}
	}
	const socket = new IpcSocket(
		'session-1',
		(cmd, args) => {
			calls.push({ cmd, args });
			return Promise.resolve();
		},
		FakeChannel,
		kind
	);
	const events: string[] = [];
	socket.onopen = () => events.push('open');
	socket.onmessage = (e) => events.push(`message:${new TextDecoder().decode(e.data)}`);
	socket.onclose = () => events.push('close');
	return { calls, socket, events, send: (m: Message) => channels[0].onmessage(m) };
}

void test('a terminal view opens on the head, passes output on, and closes when the session ends', () => {
	const { calls, socket, events, send } = fakeView();
	assert.equal(calls[0].cmd, 'terminal_open');
	assert.equal(calls[0].args.session, 'session-1');
	assert.equal(socket.readyState, WebSocket.CONNECTING);
	send(head);
	assert.equal(socket.readyState, WebSocket.OPEN);
	send(new TextEncoder().encode('ready').buffer);
	send({ end: true });
	assert.equal(socket.readyState, WebSocket.CLOSED);
	send(new TextEncoder().encode('late').buffer);
	assert.deepEqual(events, ['open', 'message:ready', 'close']);
});

void test('a session that is not running closes the view without opening it', () => {
	const { events, send } = fakeView();
	send({ error: 'That session is not running' });
	assert.deepEqual(events, ['close']);
});

void test('keys go as bytes, the size as text, and closing ends the view, all with its id', () => {
	const { calls, socket, send } = fakeView();
	send(head);
	const view = calls[0].args.view;
	socket.send(new TextEncoder().encode('hi'));
	socket.send('{"resize":[120,40]}');
	socket.close();
	assert.deepEqual(calls.slice(1), [
		{ cmd: 'terminal_send', args: { view, bytes: [104, 105] } },
		{ cmd: 'terminal_send', args: { view, text: '{"resize":[120,40]}' } },
		{ cmd: 'terminal_close', args: { view } }
	]);
	assert.equal(socket.readyState, WebSocket.CLOSED);
});

void test('a workbench connection goes over the workbench commands, with the query', () => {
	const { calls, socket, events, send } = fakeView('workbench');
	assert.deepEqual(calls[0].cmd, 'workbench_open');
	assert.equal(calls[0].args.query, 'session-1');
	send(head);
	socket.send(new Uint8Array([1, 2]));
	socket.close();
	const view = calls[0].args.view;
	assert.deepEqual(calls.slice(1), [
		{ cmd: 'workbench_send', args: { view, bytes: [1, 2] } },
		{ cmd: 'workbench_close', args: { view } }
	]);
	assert.deepEqual(events, ['open']);
});

void test('two pages in one window start their ids apart, within what a u64 and a JS number both hold', () => {
	const ids = new Set(Array.from({ length: 50 }, firstId));
	assert.equal(ids.size, 50);
	for (const id of ids) assert.ok(Number.isSafeInteger(id) && id >= 0);
});

void test("bytes from another window (the iframe's parent runs the app's callbacks) are bytes", () => {
	const theirs = runInNewContext('new ArrayBuffer(2)') as ArrayBuffer;
	assert.equal(theirs instanceof ArrayBuffer, false);
	assert.equal(isBytes(theirs), true);
	assert.equal(isBytes({ end: true }), false);
});

void test('a workbench connection passes on bytes from another window', () => {
	const { send, events } = fakeView('workbench');
	send(head);
	send(runInNewContext('new Uint8Array([104, 105]).buffer') as ArrayBuffer);
	assert.deepEqual(events, ['open', 'message:hi']);
});
