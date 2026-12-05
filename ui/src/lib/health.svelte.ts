// The server's health as its Watch stream last sent it: one stream, started by the layout, read by every view.
import { health } from './api.ts';
import { type Health, onHealthEvent } from './health.ts';

export const server: Health = $state({ tick: 0, failed: '', streamError: '' });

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
