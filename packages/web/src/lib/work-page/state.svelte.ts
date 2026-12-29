// The work queue: the issues the reader queued, per repository, in order. Its order is the priority: while the reader has
// a repository's queue started, an agent takes its first queued issue when its running one is done (the runner).
// Queuing is not the go-ahead: Start is. Stop starts nothing new and pauses the running item's agent sessions, which
// Start reopens; Stop after the current goal lets the running item finish first. Queue and Queue next are on an issue's
// page; here they move and leave. A running item stays until its goal is done or ended. Both layouts draw it.
import { page } from '$app/state';
import { create } from '@bufbuild/protobuf';
import { ConnectError } from '@connectrpc/connect';
import { tick } from 'svelte';
import { local, work } from '#lib/api.ts';
import { folderName, sessions } from '#lib/terminals.svelte.ts';
import {
	SincePrState,
	WorkControl,
	WorkRepositorySchema,
	WorkState,
	WorkStatusKind,
	type GetSinceReportResponse,
	type Orchestration,
	type WorkItem,
	type WorkRepository,
	type WorkStatus
} from '../../client/anvil/v1/work_pb.ts';

/** When the reader last opened this page. */
const SEEN = 'anvil.work.seen';

export const PR_WORDS = { [SincePrState.OPEN]: 'open', [SincePrState.MERGED]: 'merged', [SincePrState.CLOSED]: 'closed' } as Record<number, string>;
/** No control set is Stopped. */
export const controlWord = (control: WorkControl) => ({ [WorkControl.STARTED]: 'Started', [WorkControl.STOPPING]: 'Stopping after the current goal' } as Record<number, string>)[control] ?? 'Stopped';
export const CONTROLS = [
	[WorkControl.STARTED, 'Start'],
	[WorkControl.STOPPED, 'Stop'],
	[WorkControl.STOPPING, 'Stop after the current goal']
] as const;

/** A hold is a warning; a running, stopped or empty queue a quiet fact. */
export const statusTone = (k: WorkStatusKind): 'warn' | 'info' | 'muted' =>
	k === WorkStatusKind.RUNNING ? 'info' : k === WorkStatusKind.IDLE || k === WorkStatusKind.STOPPED || k === WorkStatusKind.BETWEEN ? 'muted' : 'warn';

/** The queued items only: `to` counts among them (the running one is first and stays). */
export const queuedOf = (r: WorkRepository) => r.items.filter((i) => i.state === WorkState.QUEUED);
export const isOn = (r: WorkRepository, control: WorkControl) => (r.control || WorkControl.STOPPED) === control;
export const itemKey = (item: WorkItem) => item.issueId || `lane-${item.laneId}`;
const which = (item: WorkItem) => (item.laneId ? { laneId: item.laneId } : { issueId: item.issueId });

export class WorkPage {
	#watched = $state<WorkRepository[]>([]);
	#orchestrations = $state<Orchestration[]>([]);
	/** The server's status for a repository the stream doesn't list (nothing queued, its queue stopped). */
	#idle = $state<WorkStatus>();
	/** Every added repository gets a section, so Orchestrate is there while its queue is empty (WatchWork leaves out a
	 * stopped repository with nothing queued). Read once. (Not every folder an issue names, or a started queue: an old
	 * issue filed from a goal's worktree named that worktree, a second, empty "anvil".) */
	#added = $state<string[]>();
	loaded = $state(false);
	error = $state('');
	readonly repositories = $derived.by(() => {
		const known = [...(this.#added ?? []), ...this.#orchestrations.map((o) => o.cwd)].filter((cwd, i, all) => all.indexOf(cwd) === i);
		const listed = this.#watched.filter((r) => r.items.length || r.openPrs || known.includes(r.cwd));
		const more = known
			.filter((cwd) => !listed.some((r) => r.cwd === cwd))
			.map((cwd) => create(WorkRepositorySchema, { cwd, name: folderName(cwd), control: WorkControl.STOPPED, status: this.#idle }));
		return [...listed, ...more].sort((a, b) => a.cwd.localeCompare(b.cwd));
	});

	/** "Since you left": what happened since the reader last opened this page (a day back the first time), from Anvil's
	 * ledger. This visit is the next one's start. */
	readonly since = Number(localStorage.getItem(SEEN)) || Date.now() - 24 * 3600_000;
	report = $state<GetSinceReportResponse>();
	readonly rows = $derived(this.report ? this.report.items.length + this.report.decisions.length + this.report.waits.length : 0);

	constructor() {
		localStorage.setItem(SEEN, String(Date.now()));
		void local.getLocal({}).then(
			(r) => (this.#added = r.repos.map((x) => x.path)),
			(e) => (this.error = ConnectError.from(e).rawMessage)
		);
		// A link to a repository's section (#its path, from the Goals page) arrives before it is drawn: scroll there once,
		// after both lists, so no section drawn later pushes it out of view.
		let jumped = false;
		$effect(() => {
			if (!this.loaded || !this.#added || jumped || !page.url.hash) return;
			jumped = true;
			const id = decodeURIComponent(page.url.hash.slice(1));
			void tick().then(() => document.getElementById(id)?.scrollIntoView());
		});
		$effect(() => {
			const stop = new AbortController();
			void this.#watch(stop.signal);
			return () => stop.abort();
		});
		$effect(() => {
			void this.repositories; // again whenever the queue changes
			void work.getSinceReport({ sinceMs: BigInt(this.since) }).then(
				(r) => (this.report = r),
				(e) => (this.error = ConnectError.from(e).rawMessage)
			);
		});
	}

	async #watch(signal: AbortSignal) {
		while (!signal.aborted) {
			try {
				for await (const r of work.watchWork({}, { signal })) {
					this.#watched = r.repositories;
					this.#orchestrations = r.orchestrations;
					this.#idle = r.idle;
					this.loaded = true;
					this.error = '';
				}
			} catch (e) {
				if (signal.aborted) return;
				this.error = ConnectError.from(e).rawMessage;
				await new Promise((r) => setTimeout(r, 2000));
			}
		}
	}

	orchestration = (cwd: string) => this.#orchestrations.find((o) => o.cwd === cwd);
	/** The point of contact's session, while Anvil still lists it. */
	contact = (o: Orchestration | undefined) => o && sessions.list.find((s) => s.id === o.sessionId);

	async #act(call: () => Promise<unknown>) {
		this.error = '';
		try {
			await call();
		} catch (e) {
			this.error = ConnectError.from(e).rawMessage;
		}
	}
	move = (item: WorkItem, to: number) => this.#act(() => work.moveWork({ ...which(item), to }));
	remove = (item: WorkItem) => this.#act(() => work.removeWork(which(item)));
	control = (cwd: string, control: WorkControl) => this.#act(() => work.setWorkControl({ cwd, control }));
	orchestrate = (cwd: string, on: boolean) => this.#act(() => work.setOrchestration({ cwd, on }));
}
