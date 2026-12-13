/** A duration in its largest whole unit, as a stats legend shows it: 2d, 5h, 12m, 40s. */
export function short(ms: number): string {
	const s = Math.max(0, Math.floor(ms / 1000));
	if (s >= 86_400) return `${Math.floor(s / 86_400)}d`;
	if (s >= 3_600) return `${Math.floor(s / 3_600)}h`;
	if (s >= 60) return `${Math.floor(s / 60)}m`;
	return `${s}s`;
}
