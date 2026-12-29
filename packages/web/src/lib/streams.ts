// A browser tab's live streams, each over a WebSocket of its own (crates/server/src/stream.rs): a browser opens six HTTP
// connections to Anvil, all its tabs together, and a stream over HTTP holds one. Its other calls stay on HTTP.
import { ConnectError, type Interceptor } from '@connectrpc/connect';
import { createAsyncIterable } from '@connectrpc/connect/protocol';
import { makeIpcFetch, type Message } from './ipc.ts';

/** Anvil says every 5 s that it is there (`alive`): a phone that slept can keep a dead connection that never says so. */
const SILENT_MS = 15_000;
const LOOK_MS = 5000;
const LOST = 'The connection to Anvil was lost';

type Request = { id: number; path: string; body: number[] };
type Channel = { onmessage: (message: Message) => void };

/** `plain`, with the streams over WebSockets. One whose socket never answers goes to `plain` too: a refusal's way to the
 * password page is in its headers, which a page can't read from a socket. */
export function makeStreamFetch(plain: typeof fetch, Socket: new (url: string) => WebSocket = WebSocket): typeof fetch {
	const open = new Map<number, () => void>();
	const watch = ({ id, path, body }: Request, channel: Channel) => {
		const socket = new Socket(path.replace(/^\/api\//, '/stream/'));
		socket.binaryType = 'arraybuffer';
		let heard = Date.now();
		const close = () => {
			clearInterval(look);
			open.delete(id);
			socket.onclose = socket.onmessage = null;
			socket.close();
		};
		const lost = () => {
			close();
			channel.onmessage({ error: LOST });
		};
		const look = setInterval(() => Date.now() - heard > SILENT_MS && lost(), LOOK_MS);
		open.set(id, close);
		socket.onopen = () => socket.send(Uint8Array.from(body));
		socket.onclose = lost;
		socket.onmessage = ({ data }: MessageEvent<ArrayBuffer | string>) => {
			heard = Date.now();
			const message = typeof data === 'string' ? (JSON.parse(data) as Message | { alive: true }) : data;
			if ('alive' in message) return;
			if ('end' in message || 'error' in message) close();
			channel.onmessage(message);
		};
	};
	const overSocket = makeIpcFetch(
		(cmd, args) => {
			if (cmd === 'rpc_cancel') open.get(args.id as number)?.();
			else watch(args.request as Request, args.channel as Channel);
			return Promise.resolve();
		},
		class {
			onmessage = () => {};
		}
	);
	return async (input, init) => {
		if (!new Headers(init?.headers).get('content-type')?.startsWith('application/connect+')) return plain(input, init);
		try {
			return await overSocket(input, init);
		} catch {
			init?.signal?.throwIfAborted();
			return plain(input, init);
		}
	};
}

/** A stream whose connection was lost is asked for again, once each time: its first message says everything anew. When
 * Anvil can't be reached, the stream fails, as its reader expects. */
export const watchAgain: Interceptor = (next) => async (req) => {
	if (!req.stream) return next(req);
	const sent = await Array.fromAsync(req.message);
	const ask = async () => {
		const res = await next({ ...req, message: createAsyncIterable(sent) });
		if (!res.stream) throw new Error('not a stream');
		return res;
	};
	const first = await ask();
	return {
		...first,
		message: (async function* () {
			for (let res = first; ; res = await ask()) {
				try {
					yield* res.message;
					return;
				} catch (e) {
					if (ConnectError.from(e).rawMessage !== LOST) throw e;
				}
			}
		})()
	};
};
