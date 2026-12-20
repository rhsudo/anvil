// A stalled model's label, in local HH:MM: the same words the server's stall label uses (crates/core/src/local/stall.rs).

/** `review: no output since HH:MM` for a review session, else `no reply from the model since HH:MM`, in local time. */
export function stallLabel(review: boolean, sinceMs: number | bigint): string {
	const d = new Date(Number(sinceMs));
	const hh = String(d.getHours()).padStart(2, '0');
	const mm = String(d.getMinutes()).padStart(2, '0');
	return `${review ? 'review: no output' : 'no reply from the model'} since ${hh}:${mm}`;
}
