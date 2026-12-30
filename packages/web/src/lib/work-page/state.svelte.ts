// The work queue: the issues the reader queued, per repository, in order. Its order is the priority: while the reader has
// a repository's queue started, an agent takes its first queued issue when its running one is done (the runner).
// Queuing is not the go-ahead: Start is. Stop starts nothing new and pauses the running item's agent sessions, which
// Start reopens; Stop after the current goal lets the running item finish first. Queue and Queue next are on an issue's
// page; here they move and leave. A running item stays until its goal is done or ended. Both layouts draw it.
import { page } from '$app/state';
import { create } from '@bufbuild/protobuf';
import { ConnectError } from '@connectrpc/connect';
import { tick, untrack } from 'svelte';
import { agentKey, agentOf, agentOptions, type AgentLike } from '#lib/agents.ts';
import { local, settings, work } from '#lib/api.ts';
import { shown } from '#lib/shown.svelte.ts';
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
	/** A change is on its way: the others wait. */
	busy = $state(false);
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

	/** Settings › Agents, which a repository's default agent is picked from, and each repository's (undefined: none). */
	#pool = $state<AgentLike[]>([]);
	#defaults = $state<Record<string, AgentLike | undefined>>({});

	constructor() {
		void settings.getSettings({}).then(
			(r) => (this.#pool = r.settings?.agents?.agents ?? []),
			(e) => (this.error = ConnectError.from(e).rawMessage)
		);
		$effect(() => {
			for (const { cwd } of this.repositories) {
				if (untrack(() => cwd in this.#defaults)) continue;
				untrack(() => (this.#defaults[cwd] = undefined));
				void settings.getRepoAgent({ cwd }).then(
					(r) => (this.#defaults[cwd] = r.agent),
					(e) => (this.error = ConnectError.from(e).rawMessage)
				);
			}
		});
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
		let lost = '';
		while (!signal.aborted) {
			try {
				for await (const r of work.watchWork({}, { signal })) {
					this.#watched = r.repositories;
					this.#orchestrations = r.orchestrations;
					this.#idle = r.idle;
					this.loaded = true;
					// Only the stream's own error: a refused action's stays until the next action.
					if (this.error === lost) this.error = '';
				}
			} catch (e) {
				if (signal.aborted) return;
				this.error = lost = ConnectError.from(e).rawMessage;
				await new Promise((r) => setTimeout(r, 2000));
			}
		}
	}

	orchestration = (cwd: string) => this.#orchestrations.find((o) => o.cwd === cwd);
	/** The point of contact's session, while Anvil still lists it. */
	contact = (o: Orchestration | undefined) => o && sessions.list.find((s) => s.id === o.sessionId);

	/** One at a time. `shows`: what the page shows once the stream brings the change; until then it isn't done. */
	async #act(call: () => Promise<unknown>, shows?: () => boolean) {
		if (this.busy) return;
		this.busy = true;
		this.error = '';
		try {
			await call();
			if (shows) await shown(shows);
		} catch (e) {
			this.error = ConnectError.from(e).rawMessage;
		} finally {
			this.busy = false;
		}
	}
	#at = (item: WorkItem) => this.#watched.map((r) => queuedOf(r).findIndex((i) => itemKey(i) === itemKey(item))).find((at) => at >= 0) ?? -1;
	move = (item: WorkItem, to: number) => this.#act(() => work.moveWork({ ...which(item), to }), () => [to, -1].includes(this.#at(item)));
	remove = (item: WorkItem) => this.#act(() => work.removeWork(which(item)), () => this.#at(item) < 0);
	control = (cwd: string, control: WorkControl) => this.#act(() => work.setWorkControl({ cwd, control }), () => this.repositories.some((r) => r.cwd === cwd && isOn(r, control)));
	/** The repository's default agent: its work runs on it unless an issue or a start names another. */
	defaultAgent = (cwd: string) => {
		const agent = this.#defaults[cwd];
		return { value: agent ? agentKey(agent) : '', options: [{ value: '', label: 'None: the agents of Settings › Agents take turns' }, ...agentOptions(this.#pool, agent)] };
	};
	setDefaultAgent = (cwd: string, key: string) =>
		this.#act(async () => {
			const agent = agentOf(key, this.#pool, this.#defaults[cwd]);
			const { outcome } = await settings.changeSetting({ change: { case: 'repoAgent', value: { cwd, agent: agent && { kind: agent.kind, model: agent.model } } } });
			if (outcome.case !== 'saved') throw new Error(outcome.case === 'refused' ? outcome.value : 'Anvil did not save the default agent.');
			this.#defaults[cwd] = agent;
		});
	orchestrate = (cwd: string, on: boolean) => this.#act(() => work.setOrchestration({ cwd, on }), () => !!this.orchestration(cwd) === on);
}
