/** A duration in its largest whole unit, as a stats legend shows it: 2d, 5h, 12m, 40s. */
export function short(ms: number): string {
	const s = Math.max(0, Math.floor(ms / 1000));
	if (s >= 86_400) return `${Math.floor(s / 86_400)}d`;
	if (s >= 3_600) return `${Math.floor(s / 3_600)}h`;
	if (s >= 60) return `${Math.floor(s / 60)}m`;
	return `${s}s`;
}

/** Time spent, precise enough to compare: `short`, with the next unit down from an hour on: 2h13m, 1d4h, 12m. */
export function spent(ms: number): string {
	const m = Math.floor(ms / 60_000);
	const rest = m >= 1_440 ? `${Math.floor((m % 1_440) / 60)}h` : m >= 60 ? `${m % 60}m` : '0';
	return parseInt(rest) ? `${short(ms)}${rest}` : short(ms);
}

/** How long a run has gone on, as its clock: 0:07, 12:40. */
export function mmss(ms: number): string {
	const s = Math.max(0, Math.floor(ms / 1000));
	return `${Math.floor(s / 60)}:${String(s % 60).padStart(2, '0')}`;
}

/** A moment (epoch ms) as its date and time. */
export const dateTime = (ms: bigint) => new Date(Number(ms)).toLocaleString();

/** When something happened (ISO-8601): its clock time, with the date when it isn't today, and its age: 9:47 PM · 12m ago. */
export function clock(at: string, now: number): string {
	const then = new Date(at);
	const date = then.toDateString() === new Date(now).toDateString() ? {} : ({ month: 'short', day: 'numeric' } as const);
	return `${then.toLocaleString(undefined, { ...date, hour: 'numeric', minute: '2-digit' })} · ${short(now - then.getTime())} ago`;
}

/** A state as words: `in_progress` → In progress, `group 1` → Group 1. */
export const stateWord = (state: string) => (state[0]?.toUpperCase() ?? '') + state.slice(1).replaceAll('_', ' ');

type StatsLike = { timeline: { state: string; startedMs: bigint }[]; leadMs: bigint; cycleMs: bigint };

/** A record's stats in one line, for lists and cards: its current state and how long it has been in it, then lead and
 * cycle time once set. Empty with no timeline. */
export function compact(stats: StatsLike | undefined, now: number): string {
	const last = stats?.timeline.at(-1);
	if (!stats || !last) return '';
	const parts = [`${stateWord(last.state)} ${short(now - Number(last.startedMs))}`];
	if (stats.leadMs) parts.push(`lead ${short(Number(stats.leadMs))}`);
	if (stats.cycleMs) parts.push(`cycle ${short(Number(stats.cycleMs))}`);
	return parts.join(' · ');
}
