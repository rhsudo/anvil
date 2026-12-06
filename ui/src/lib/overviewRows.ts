// The Overview's rows in the design system's shape. Every word is the server's; this only renames and picks tones.
import type { OverviewRowData, Tone } from '@anvil/design-system';

/** What is read of a server `OverviewRow` (structural: the generated client does not load under `node --test`). */
export interface ServerRow {
	id: string;
	member?: { url: string; title: string; number: number; repo: string };
	reasons: { label: string; tone: string }[];
	person: string;
	mergeNotes: { text: string }[];
	since: bigint;
	sinceLabel: string;
	waiting: string;
	stale: boolean;
	staleLabel: string;
	staleTitle: string;
	description: string;
	title: string;
	link: string;
}

// The server's tone words (queue.proto: OverviewReason, ReviewStatus) as the design system names them.
const TONES: Record<string, Tone> = { review: 'review', danger: 'danger', warning: 'warn', success: 'ok', info: 'info', muted: 'muted' };

/** A server tone word as a design-system tone; an unknown one is muted. */
export const tone = (word: string): Tone => TONES[word] ?? 'muted';

/** A server row for `OverviewLanes`; `source` keeps the server row for the row's actions. */
export function overviewRow<T extends ServerRow>(r: T, href: string): OverviewRowData & { source: T } {
	const m = r.member ?? { url: '', title: '', number: 0, repo: '' };
	return {
		key: r.id,
		url: m.url,
		href,
		title: r.title || m.title,
		number: m.number,
		repo: m.repo,
		person: r.person || undefined,
		reasons: r.reasons.map((reason) => ({ label: reason.label, tone: tone(reason.tone) })),
		notes: r.mergeNotes.map((n) => n.text),
		link: r.link || undefined,
		description: r.description || undefined,
		waiting: r.waiting,
		waitingTitle: `Waiting ${r.sinceLabel}, ${new Date(Number(r.since)).toLocaleString()}`,
		stale: r.stale ? { label: r.staleLabel, title: r.staleTitle } : undefined,
		source: r
	};
}
