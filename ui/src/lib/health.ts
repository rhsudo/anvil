// The server's health and how a check or a stream event changes it; the calls themselves are in health.svelte.ts.
export interface Health {
	tick: number;
	/** Why the server's supervision tree gave up; empty while it runs. */
	failed: string;
	/** Why the stream last stopped; cleared by its next event. */
	streamError: string;
}

/** A check says whether the tree runs now: it sets the failure, and clears one an Anvil restart has fixed. */
export function onHealthCheck(state: Health, check: { failed: string }) {
	state.failed = check.failed;
}

/** A stream event moves the home page's tick. The banner's `failed` is Check's alone: two writers could disagree. */
export function onHealthEvent(state: Health, event: { tick: bigint; failed: string }) {
	state.streamError = '';
	if (!event.failed) state.tick = Number(event.tick);
}
