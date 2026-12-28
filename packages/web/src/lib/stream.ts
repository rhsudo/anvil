import { ConnectError } from '@connectrpc/connect';

/** Reads a server stream into `onmessage` until it is stopped; an error lands in `onerror`. */
export function follow<T>(read: (signal: AbortSignal) => AsyncIterable<T>, onmessage: (m: T) => void, onerror: (e: string) => void) {
	const abort = new AbortController();
	void (async () => {
		try {
			for await (const m of read(abort.signal)) {
				// One that had arrived as it was stopped belongs to what was followed before.
				if (abort.signal.aborted) return;
				onmessage(m);
			}
		} catch (e) {
			if (!abort.signal.aborted) onerror(ConnectError.from(e).rawMessage);
		}
	})();
	return () => abort.abort();
}

/** A stream's first message, which carries the whole state; then the stream is stopped. */
export async function first<T>(read: (signal: AbortSignal) => AsyncIterable<T>): Promise<T> {
	const abort = new AbortController();
	try {
		for await (const s of read(abort.signal)) return s;
		throw new Error('the stream ended without a message');
	} finally {
		abort.abort();
	}
}
