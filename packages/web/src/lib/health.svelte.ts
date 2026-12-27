// The server's health: the failed banner (every page) polls Check; the tick in Settings › Diagnostics reads the Watch stream.
import { health } from './api.ts';
import { type Health, onHealthCheck, onHealthEvent, onHealthMissed } from './health.ts';

export const server: Health = $state({ tick: 0, failed: '', streamError: '', missed: 0 });

/** How often the banner asks. A poll, not a stream: each open stream holds one of the browser's six connections. */
const POLL_MS = 5000;

/** Asks Check until `signal` aborts. An unanswered check (Anvil restarting, or gone) is counted: two in a row and
 * the status bar says the server is unreachable (`unreachable`), until it answers again. */
export async function pollHealth(signal: AbortSignal) {
	while (!signal.aborted) {
		try {
			onHealthCheck(server, await health.check({}, { signal }));
		} catch {
			if (signal.aborted) return;
			onHealthMissed(server);
		}
		await new Promise((r) => setTimeout(r, POLL_MS));
	}
}

/** Reads the stream until `signal` aborts, reconnecting after a failure (Anvil restarted). */
export async function watchHealth(signal: AbortSignal) {
	while (!signal.aborted) {
		try {
			for await (const event of health.watch({}, { signal })) onHealthEvent(server, event);
		} catch (e) {
			if (signal.aborted) return;
			server.streamError = (e as Error).message;
		}
		await new Promise((r) => setTimeout(r, 2000));
	}
}
