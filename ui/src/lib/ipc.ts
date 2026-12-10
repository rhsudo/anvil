// Inside the Tauri app the page reaches the API over IPC instead of HTTP (goals/tauri, group 3). connect-web takes a
// `fetch`; this one sends the request to the app's `rpc_fetch` command and builds the `Response` from the frames that
// come back on a Channel, so the Connect protocol and every page stay the same as in a browser tab.
import { Channel, invoke } from '@tauri-apps/api/core';
import { openUrl } from '@tauri-apps/plugin-opener';

/** What `rpc_fetch` sends back (app/src-tauri/src/main.rs): raw body chunks, and JSON for the rest. */
export type Message =
	| ArrayBuffer
	| { head: { status: number; headers: [string, string][] } }
	| { end: true }
	| { error: string };

type Invoke = (cmd: string, args: Record<string, unknown>) => Promise<unknown>;
type NewChannel = new () => { onmessage: (message: Message) => void };

/**
 * A body chunk. Not `instanceof ArrayBuffer`: in the Workbench sub-tab's iframe the app's callbacks run in the parent
 * window, whose `ArrayBuffer` is another one.
 */
export function isBytes(message: unknown): message is ArrayBuffer {
	return Object.prototype.toString.call(message) === '[object ArrayBuffer]';
}

export function inTauri(): boolean {
	return typeof window !== 'undefined' && '__TAURI_INTERNALS__' in window;
}

/**
 * Where a page's call and view ids start. The app keeps one id space per window, and the Workbench sub-tab's iframe is
 * a second page in it: counting from 0, each page would reuse the other's ids, and the app stops the older call.
 */
export function firstId(): number {
	return crypto.getRandomValues(new Uint32Array(1))[0] * 2 ** 20;
}

export function makeIpcFetch(call: Invoke, ChannelOf: NewChannel): typeof fetch {
	let next = firstId();
	return async (input, init) => {
		const id = next++;
		const url = new URL(input instanceof Request ? input.url : String(input), 'http://app');
		const signal = init?.signal ?? undefined;
		signal?.throwIfAborted();
		const body = init?.body == null ? [] : [...new Uint8Array(await new Response(init.body).arrayBuffer())];
		return new Promise<Response>((resolve, reject) => {
			let stream: ReadableStreamDefaultController<Uint8Array> | undefined;
			let done = false;
			// Before the head the fetch fails, as on a network error; after it, the body does.
			const fail = (reason: unknown) => {
				const error = reason instanceof Error ? reason : new TypeError(String(reason));
				if (done) return;
				done = true;
				if (stream) stream.error(error);
				else reject(error);
			};
			const channel = new ChannelOf();
			channel.onmessage = (message) => {
				if (done) return;
				if (isBytes(message)) {
					stream?.enqueue(new Uint8Array(message));
				} else if ('head' in message) {
					const body = new ReadableStream<Uint8Array>({ start: (c) => (stream = c) });
					resolve(new Response(body, message.head));
				} else if ('end' in message) {
					done = true;
					stream?.close();
				} else {
					fail(new TypeError(message.error));
				}
			};
			// A page that closes aborts its streams: the call ends in the app, as a closed connection does.
			signal?.addEventListener(
				'abort',
				() => {
					call('rpc_cancel', { id }).catch(fail);
					fail(signal.reason);
				},
				{ once: true }
			);
			const headers = [...new Headers(init?.headers).entries()];
			const path = url.pathname + url.search;
			call('rpc_fetch', { request: { id, method: init?.method ?? 'GET', path, headers, body }, channel }).catch(fail);
		});
	};
}

export const ipcFetch = makeIpcFetch(invoke, Channel);

let nextView = firstId();

/**
 * A terminal view in the app (goals/tauri, group 4): the part of `WebSocket` that `Terminal.svelte` uses, over the
 * app's terminal commands instead of `/terminal/{id}`, so its reconnect logic stays the same. No token: only the app's
 * own page reaches these commands. With `kind` 'workbench', a connection to the workbench's server over its
 * `workbench_*` commands instead of `/workbench/socket`; `target` is then VS Code's query.
 */
export class IpcSocket {
	readyState: number = WebSocket.CONNECTING;
	binaryType = 'arraybuffer';
	onopen: (() => void) | null = null;
	onmessage: ((e: { data: ArrayBuffer }) => void) | null = null;
	onclose: (() => void) | null = null;
	readonly #view = nextView++;
	readonly #call: Invoke;
	readonly #kind: 'terminal' | 'workbench';

	constructor(target: string, call: Invoke = invoke, ChannelOf: NewChannel = Channel, kind: 'terminal' | 'workbench' = 'terminal') {
		this.#call = call;
		this.#kind = kind;
		const channel = new ChannelOf();
		channel.onmessage = (message) => {
			if (this.readyState === WebSocket.CLOSED) return;
			if (isBytes(message)) {
				this.onmessage?.({ data: message });
			} else if ('head' in message) {
				this.readyState = WebSocket.OPEN;
				this.onopen?.();
			} else {
				// The session ended, or it isn't running.
				this.readyState = WebSocket.CLOSED;
				this.onclose?.();
			}
		};
		const opened = kind === 'terminal' ? { session: target } : { query: target };
		call(`${kind}_open`, { view: this.#view, ...opened, channel }).catch(() => {
			this.readyState = WebSocket.CLOSED;
			this.onclose?.();
		});
	}

	/** Keys as bytes; the view's size as its JSON text, as over the WebSocket. */
	// shortcut: bytes cross IPC as a JSON number array; send a raw body (`invoke` with a Uint8Array) if the workbench's
	// traffic makes it slow.
	send(data: string | Uint8Array): void {
		const input = typeof data === 'string' ? { text: data } : { bytes: [...data] };
		this.#call(`${this.#kind}_send`, { view: this.#view, ...input }).catch(() => undefined);
	}

	close(): void {
		this.readyState = WebSocket.CLOSED;
		this.#call(`${this.#kind}_close`, { view: this.#view }).catch(() => undefined);
	}
}

/** In the app, a link to another site (Forgejo, a CI job) opens in the default browser, not in Anvil's window. */
export function openExternal(event: MouseEvent): void {
	if (!inTauri() || event.defaultPrevented) return;
	const link = event.target instanceof Element ? event.target.closest('a[href]') : null;
	if (!(link instanceof HTMLAnchorElement) || link.origin === location.origin) return;
	event.preventDefault();
	openUrl(link.href).catch((e: unknown) => console.error('opening a link failed', e));
}
