// What the model is doing and what waits (G8): one stream, started by the layout, shown in the status bar.
import { agent } from './api.ts';
import type { QueueCall } from '../client/anvil/v1/agent_pb.ts';

export const modelQueue = $state({ running: [] as QueueCall[], waiting: [] as QueueCall[] });

/** Reads the queue until `signal` aborts, reconnecting after a failure (Anvil restarted). */
export async function watchModelQueue(signal: AbortSignal) {
	while (!signal.aborted) {
		try {
			for await (const q of agent.watchModelQueue({}, { signal })) {
				modelQueue.running = q.runningCalls;
				modelQueue.waiting = q.waitingCalls;
			}
		} catch {
			if (signal.aborted) return;
		}
		modelQueue.running = modelQueue.waiting = [];
		await new Promise((r) => setTimeout(r, 3000));
	}
}
