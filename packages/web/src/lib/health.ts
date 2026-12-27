// The server's health and how a check or a stream event changes it; the calls themselves are in health.svelte.ts.
export interface Health {
	tick: number;
	/** Why the server's supervision tree gave up; empty while it runs. */
	failed: string;
	/** Why the stream last stopped; cleared by its next event. */
	streamError: string;
	/** Checks in a row that got no answer; the next answer resets it. */
	missed: number;
}

/** Checks in a row unanswered before the server counts as unreachable: a restart is shorter, so it never flashes. */
export const MISSES = 2;

/** No answer: the server may be restarting, or gone. */
export function onHealthMissed(state: Health) {
	state.missed += 1;
}

/** Gone, not restarting: MISSES checks in a row went unanswered. */
export const unreachable = (state: Health) => state.missed >= MISSES;

/** A check says whether the tree runs now: it sets the failure, and clears one an Anvil restart has fixed. */
export function onHealthCheck(state: Health, check: { failed: string }) {
	state.failed = check.failed;
	state.missed = 0;
}

/** A stream event moves the tick in Settings › Diagnostics. The banner's `failed` is Check's alone: two writers could disagree. */
export function onHealthEvent(state: Health, event: { tick: bigint; failed: string }) {
	state.streamError = '';
	if (!event.failed) state.tick = Number(event.tick);
}
