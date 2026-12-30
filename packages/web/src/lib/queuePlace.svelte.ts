// Where an issue, or a lane's goal, is in its repository's work queue: followed live, queued and taken out. The issue's page
// and the goal's page both have one, drawn by QueueControls.svelte.
import { ConnectError } from '@connectrpc/connect';
import type { AgentLike } from '#lib/agents.ts';
import { work } from '#lib/api.ts';
import { WorkState, type WorkItem } from '../client/anvil/v1/work_pb.ts';

/** What AddWork takes: an issue, or a lane instead. */
export interface Queued {
	issueId: string;
	laneId: bigint;
}

/** What QueueControls.svelte draws: a page with a queue place. Its actions run one at a time (`busy`). */
export interface Queueing {
	readonly queue: QueuePlace;
	readonly busy: boolean;
	/** The reader marked it ready for work: without that the queue refuses it. */
	readonly marked: boolean;
	/** Its goal's plan is approved: the queue takes the goal. */
	readonly approved: boolean;
	enqueue: (next: boolean) => Promise<unknown>;
	takeOut: () => Promise<unknown>;
	markReady: (ready: boolean) => Promise<unknown>;
}

/** Create it as the page starts. */
export class QueuePlace {
	/** Its item, as the queue last sent it; none when it isn't queued. */
	item = $state.raw<WorkItem>();
	/** 0 running, 1 next, …; -1 not queued. */
	place = $state(-1);
	/** Why the queue can't be read, until it can. */
	lost = $state('');
	readonly #which: () => Queued;

	constructor(which: () => Queued) {
		this.#which = which;
		const issueId = $derived(which().issueId);
		const laneId = $derived(which().laneId);
		$effect(() => {
			this.item = undefined;
			this.place = -1;
			if (!issueId && !laneId) return;
			const stop = new AbortController();
			void this.#follow({ issueId, laneId }, stop.signal);
			return () => stop.abort();
		});
	}

	async #follow({ issueId, laneId }: Queued, signal: AbortSignal) {
		while (!signal.aborted) {
			try {
				for await (const r of work.watchWork({}, { signal })) {
					const items = r.repositories.find((repo) => repo.items.some((i) => i.issueId === issueId && i.laneId === laneId))?.items ?? [];
					this.item = items.find((i) => i.issueId === issueId && i.laneId === laneId);
					this.place = !this.item ? -1 : this.item.state === WorkState.RUNNING ? 0 : items.filter((i) => i.state === WorkState.QUEUED).indexOf(this.item) + 1;
					this.lost = '';
				}
			} catch (e) {
				if (signal.aborted) return;
				this.lost = ConnectError.from(e).rawMessage;
				await new Promise((r) => setTimeout(r, 2000));
			}
		}
	}

	add = (how: { next: boolean; oneShot?: boolean; readerMerges?: boolean; agent?: AgentLike }) => work.addWork({ ...this.#which(), ...how });
	remove = () => work.removeWork(this.#which());
}
