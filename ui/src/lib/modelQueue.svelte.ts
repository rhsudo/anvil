// What the model is doing and what waits (G8): one stream, started by the layout, shown in the status bar.
import { agent } from './api.ts';

export const modelQueue = $state({ running: [] as string[], waiting: [] as string[] });

/** Reads the queue until `signal` aborts, reconnecting after a failure (Anvil restarted). */
export async function watchModelQueue(signal: AbortSignal) {
	while (!signal.aborted) {
		try {
			for await (const q of agent.watchModelQueue({}, { signal })) {
				modelQueue.running = q.running;
				modelQueue.waiting = q.waiting;
			}
		} catch {
			if (signal.aborted) return;
		}
		modelQueue.running = modelQueue.waiting = [];
		await new Promise((r) => setTimeout(r, 3000));
	}
}
