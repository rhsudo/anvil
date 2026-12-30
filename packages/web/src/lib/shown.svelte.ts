// A call's answer can come before the stream that shows its result. An action that waits here before it ends keeps its
// button busy (`press`) until the reader sees what it did.

/** Ends when `is` holds, or after 10 s, as optimistic.ts gives up: the stream broke, or someone undid it meanwhile. */
export function shown(is: () => boolean): Promise<void> {
	return new Promise((done) => {
		const end = () => {
			clearTimeout(limit);
			stop();
			done();
		};
		const limit = setTimeout(end, 10_000);
		// An effect first runs after this function: `stop` is there.
		const stop = $effect.root(() => {
			$effect(() => {
				if (is()) end();
			});
		});
	});
}
