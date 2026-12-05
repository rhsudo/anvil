// The health stream's state and how one event changes it; the stream itself is in health.svelte.ts.
export interface Health {
	tick: number;
	/** Why the server's supervision tree gave up; empty while it runs. */
	failed: string;
	/** Why the stream last stopped; cleared by its next event. */
	streamError: string;
}

/** A tick comes only from a running tree, so it clears a failure an Anvil restart has fixed. */
export function onHealthEvent(state: Health, event: { tick: bigint; failed: string }) {
	state.streamError = '';
	if (event.failed) state.failed = event.failed;
	else {
		state.failed = '';
		state.tick = Number(event.tick);
	}
}
