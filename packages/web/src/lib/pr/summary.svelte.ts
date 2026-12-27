// The Summary of a pull request, for both layouts: its description, then one timeline of pushes, reviews, comments and
// events, oldest first. Code threads (../comments.svelte.ts) take their place by their first comment's time.
import { ConnectError } from '@connectrpc/connect';
import { pr } from '#lib/api.ts';
import { comments } from '#lib/comments.svelte.ts';
import { stateWord } from '#lib/duration.ts';
import type { GetSummaryResponse, ReviewThread, TimelineEntry } from '../../client/anvil/v1/pr_pb.ts';
import type { PrView } from './state.svelte.ts';
import { day } from './timeline.ts';

export type Row = { kind: 'day'; key: string; label: string } | { kind: 'entry'; key: string; entry: TimelineEntry } | { kind: 'thread'; key: string; thread: ReviewThread };

/** The donor's BIG_GROUP: a longer push or bot run shows a summary and a preview until Show all. */
export const BIG_GROUP = 8;

export class Summary {
	data = $state<GetSummaryResponse>();
	error = $state('');
	/** The groups unfolded, by their entry's key. */
	open = $state<Record<string, boolean>>({});
	/** How far the phone's Summary is scrolled: it is not mounted while another tab shows. */
	place = 0;

	readonly statWords = $derived.by(() => Object.fromEntries((this.data?.stats?.totals ?? []).map((t) => [t.state, stateWord(t.state)])));

	/** Entries with a day line before the first entry of each day, as the donor's rail parts days. */
	readonly rows = $derived.by(() => {
		const out: Row[] = [];
		const timed: { at: string; row: Row }[] = [
			...(this.data?.entries ?? []).map((entry) => ({ at: entry.at, row: { kind: 'entry' as const, key: entry.key, entry } })),
			...(comments.data?.threads ?? []).map((thread) => ({ at: thread.comments[0]?.createdAt ?? '', row: { kind: 'thread' as const, key: `thread:${thread.id}`, thread } }))
		];
		// Stable: a thread posted with its review comes after it.
		timed.sort((a, b) => Date.parse(a.at) - Date.parse(b.at));
		let last = '';
		for (const { at, row } of timed) {
			const label = day(at);
			if (label !== last) out.push({ kind: 'day', key: `day:${label}`, label });
			last = label;
			out.push(row);
		}
		return out;
	});
	/** The timeline's entries and code threads, not its day headings. */
	readonly events = $derived.by(() => this.rows.filter((r) => r.kind !== 'day').length);

	constructor(view: PrView) {
		$effect(() => {
			const ref = view.prRef;
			void view.updatedAt;
			if (!view.loaded) return;
			let current = true;
			this.error = '';
			pr.getSummary({ pr: ref })
				.then((s) => current && (this.data = s))
				.catch((e) => current && (this.error = ConnectError.from(e).rawMessage));
			return () => (current = false);
		});
	}

	/** Another PR, or Retry: forget the last one's. */
	reset() {
		this.data = undefined;
		this.error = '';
		this.open = {};
		this.place = 0;
	}
}
