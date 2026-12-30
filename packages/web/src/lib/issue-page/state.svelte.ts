// One issue's page (`?id=`), its behaviour written once for both layouts (Desktop.svelte, Phone.svelte): the issue as Anvil
// has it, followed live (WatchIssue), with its goals, its place in the work queue and its history, and the calls to the server.
// What is changed in a part of its own is beside this: properties.svelte.ts, moves.svelte.ts and edit.svelte.ts.
import { resolve } from '$app/paths';
import { page } from '$app/state';
import { ConnectError } from '@connectrpc/connect';
import { untrack } from 'svelte';
import { agentLabel, agentOf, agentOptions, type AgentLike } from '#lib/agents.ts';
import { loadAi } from '#lib/ai.svelte.ts';
import { goal, issue as issues, local, settings, work } from '#lib/api.ts';
import { prParams } from '#lib/links.ts';
import { phoneWindow } from '#lib/phone.svelte.ts';
import { issuePrHref } from '#lib/prLinks.ts';
import { shown } from '#lib/shown.svelte.ts';
import { Starter } from '#lib/starter.svelte.ts';
import { showInDock } from '#lib/terminals.svelte.ts';
import type { Goal } from '../../client/anvil/v1/goal_pb.ts';
import { IssueGrooming, TicketDecision, type GetIssueResponse, type Issue } from '../../client/anvil/v1/issue_pb.ts';
import type { LocalPrItem } from '../../client/anvil/v1/local_pb.ts';
import { WorkState } from '../../client/anvil/v1/work_pb.ts';
import { groupsOf, isComment, timelineOf } from './activity.ts';
import { keepComment, unsentComment } from './unsent.ts';

const GROOMED: Record<number, string> = {
	[IssueGrooming.CREATED]: 'you created it',
	[IssueGrooming.APPROVED]: 'you approved its proposal',
	[IssueGrooming.LANE_PRIORITY]: 'you set its lane and priority',
	[IssueGrooming.MARKED]: 'you marked it ready'
};

/** An issue's page: create it as the page starts. It outlives a change of layout. */
export class IssuePage {
	readonly id = $derived(page.url.searchParams.get('id') ?? '');
	got = $state<GetIssueResponse>();
	readonly issue = $derived(this.got?.issue);
	error = $state('');
	streamError = $state('');
	goals = $state<Goal[]>([]);

	readonly bug = $derived(this.issue?.type === 'bug');
	readonly oneShots = $derived(this.bug || this.issue?.type === 'correction');
	readonly deferred = $derived(this.issue?.ticketDecision === TicketDecision.DEFER);
	/** How the reader groomed it, once it is ready for work. */
	readonly groomed = $derived(this.issue?.ready ? GROOMED[this.issue.groomed] : undefined);
	/** Saved, and neither closed nor parked: work can start on it by hand, and it can be queued. */
	readonly workable = $derived(!!this.issue && ['saved', 'filed'].includes(this.issue.progress) && ['open', 'in_progress'].includes(this.issue.state));
	/** A goal being set up or worked on hides the start (Anvil refuses a second one). */
	readonly live = $derived(this.goals.some((g) => ['setup', 'ready'].includes(g.progress)));
	/** The work queue takes a goal whose plan the reader approved, or a bug or a correction as a one-shot. */
	readonly approved = $derived(this.goals.some((g) => g.progress === 'ready'));
	readonly startable = $derived(this.workable && !this.live);

	/** What is set up: a goal or a one-shot, with which CLI, and (one-shot only) a PR at start. A bug never gets a goal. */
	picks = $state<'setup' | 'oneshot'>('setup');
	readonly mode = $derived(this.bug ? 'oneshot' : this.picks);
	readonly starter = new Starter(() => this.got?.issue?.cwd ?? '');
	openPr = $state(false);
	/** The phone asks how before it sets a goal up. */
	choosing = $state(false);
	/** An action runs: the others wait. */
	busy = $state(false);

	/** Where this issue is in its repository's work queue: 0 running, 1 next, …; -1 not queued. */
	place = $state(-1);
	queuedOneShot = $state(false);
	/** The goal its running item works on. */
	runningGoal = $state('');
	/** "I merge this one": the reader merges its PR, never the point of contact. Set before queueing, or on the item. */
	readerMerges = $state(false);
	/** The issue's named agent, a copy of one in Settings › Agents: none, the repository's default, else the pool's turn. */
	picked = $state<AgentLike>();
	#pool = $state<AgentLike[]>([]);
	readonly agentOptions = $derived([
		{ value: '', label: this.starter.preset ? `The default agent: ${agentLabel(this.starter.preset)}` : "The pool's turn" },
		...agentOptions(this.#pool, this.picked)
	]);

	/** Link PR is open, its field and the repository's open Local PRs not linked yet. */
	linking = $state(false);
	prUrl = $state('');
	localPrs = $state<LocalPrItem[]>([]);
	/** The text just copied, for a moment. */
	copied = $state('');

	/** Activity's filter: everything, the comments alone, or the recorded changes. */
	shows = $state('all');
	/** Grouped under the state the issue was in (itsaplan's Status), and newest first; both the reader's choice. */
	byState = $state(true);
	newest = $state(true);
	readonly #timeline = $derived(this.got ? timelineOf(this.got) : []);
	readonly views = $derived([
		{ id: 'all', label: 'All', count: this.#timeline.length },
		{ id: 'comments', label: 'Comments', count: this.#timeline.filter(isComment).length },
		{ id: 'history', label: 'History', count: this.#timeline.filter((e) => !isComment(e)).length }
	]);
	readonly #shown = $derived(this.shows === 'all' ? this.#timeline : this.#timeline.filter((e) => isComment(e) === (this.shows === 'comments')));
	readonly groups = $derived(groupsOf(this.#shown, this.got?.stats?.timeline ?? [], this.byState, this.newest));

	comment = $state('');
	commenting = $state(false);

	constructor() {
		// The issue as the server last sent it, again after every recorded change (from this page or any other).
		$effect(() => {
			const { id } = this;
			if (!id) return;
			const stop = new AbortController();
			void this.#follow(id, stop.signal);
			return () => stop.abort();
		});
		$effect(() => {
			const { id } = this;
			if (!id) return;
			const stop = new AbortController();
			void this.#followQueue(id, stop.signal);
			return () => stop.abort();
		});
		// The phone's text for this issue, typed and not sent; another issue opened in this page never gets it.
		$effect(() => {
			const { id } = this;
			this.comment = untrack(phoneWindow) ? unsentComment(id) : '';
		});
		void settings.getSettings({}).then(
			(r) => (this.#pool = (r.settings?.agents?.agents ?? []).map((a) => ({ kind: a.kind, model: a.model }))),
			(e) => (this.error = ConnectError.from(e).rawMessage)
		);
	}

	async #follow(id: string, signal: AbortSignal) {
		while (!signal.aborted) {
			try {
				for await (const r of issues.watchIssue({ id }, { signal })) {
					this.got = r.issue;
					this.streamError = '';
					this.goals = (await goal.listGoals({})).goals.filter((g) => g.issueId === id);
				}
			} catch (e) {
				if (signal.aborted) return;
				this.streamError = ConnectError.from(e).rawMessage;
				await new Promise((r) => setTimeout(r, 2000));
			}
		}
	}

	async #followQueue(id: string, signal: AbortSignal) {
		try {
			for await (const r of work.watchWork({}, { signal })) {
				const mine = r.repositories.flatMap((repo) => repo.items.filter((i) => i.issueId === id).map((i) => ({ i, at: i.state === WorkState.RUNNING ? 0 : repo.items.filter((x) => x.state === WorkState.QUEUED).indexOf(i) + 1 })));
				this.place = mine[0]?.at ?? -1;
				this.queuedOneShot = mine[0]?.i.oneShot ?? false;
				this.runningGoal = this.place === 0 ? (mine[0]?.i.goalId ?? '') : '';
				if (mine[0]) {
					this.readerMerges = mine[0].i.readerMerges;
					const a = mine[0].i.agent;
					this.picked = a ? { kind: a.kind, model: a.model } : undefined;
				}
			}
		} catch (e) {
			if (!signal.aborted) this.error = ConnectError.from(e).rawMessage;
		}
	}

	/** Calls Anvil; a refusal shows. Whether Anvil took it. */
	async #call(call: () => Promise<unknown>) {
		this.error = '';
		try {
			await call();
			return true;
		} catch (e) {
			this.error = ConnectError.from(e).rawMessage;
			return false;
		}
	}
	/** One at a time. `shows`: what the page shows once a stream brings the result; until then it isn't done. */
	async #act(call: () => Promise<unknown>, shows?: () => boolean) {
		if (this.busy) return false;
		const { id } = this;
		this.busy = true;
		const took = await this.#call(call);
		if (took && shows) await shown(() => this.id !== id || shows());
		this.busy = false;
		return took;
	}

	/** The issue an action returned: the stream's comes after it. */
	changed = (issue: Issue) => {
		if (this.got) this.got.issue = issue;
	};

	choose = () => {
		this.error = '';
		this.choosing = true;
		void loadAi();
	};
	start = async () => {
		const { id, mode, openPr } = this;
		const { cli: kind } = this.starter;
		const started = await this.#act(async () => {
			const model = this.starter.model();
			const r = mode === 'setup' ? await goal.startSetup({ issueId: id, kind, model }) : await goal.oneShot({ issueId: id, kind, model, openPr });
			showInDock(r.sessionId);
		}, () => this.live);
		if (started) this.choosing = false;
	};
	/** Start work by hand: a worktree on a new branch, a shell there, the issue in progress. */
	startWork = () => this.#act(async () => showInDock((await issues.startWork({ id: this.id })).sessionId));

	/** The reader's mark: only an issue marked ready for work can be queued. */
	markReady = (ready: boolean) => this.#act(() => issues.setIssueReady({ id: this.id, ready }), () => this.issue?.ready === ready);
	enqueue = (next: boolean, oneShot = false) => this.#act(() => work.addWork({ issueId: this.id, next, oneShot, readerMerges: this.readerMerges, agent: this.picked }), () => this.place >= 0);
	/** Before it is queued the pick waits for it; then the queued item has it. */
	pickAgent = async (key: string) => {
		this.picked = agentOf(key, this.#pool, this.picked);
		if (this.place >= 0) await this.#call(() => work.setWorkAgent({ issueId: this.id, agent: this.picked }));
	};
	setReaderMerges = async (on: boolean) => {
		this.readerMerges = on;
		if (this.place >= 0) await this.#call(() => work.setWorkMerge({ issueId: this.id, readerMerges: on }));
	};

	/** The phone keeps the comment from the first letter on: it may drop a page it locked with. */
	typeComment = (text: string) => {
		this.comment = text;
		keepComment(this.id, text);
	};
	/** Whether Anvil has it: its text goes only then, but for what was typed meanwhile. */
	async addComment() {
		if (this.commenting) return false;
		const { id, comment: body } = this;
		this.commenting = true;
		const added = await this.#call(() => issues.addIssueComment({ id, body }));
		this.commenting = false;
		if (added && unsentComment(id) === body) keepComment(id, '');
		if (added && this.id === id && this.comment === body) this.comment = '';
		return added;
	}

	openLinking = async () => {
		this.linking = !this.linking;
		this.prUrl = '';
		this.localPrs = [];
		if (!this.linking || !this.got?.issue) return;
		const linked = this.got.links.map((l) => l.url);
		const { cwd } = this.got.issue;
		try {
			this.localPrs = (await local.listLocalPrs({ path: cwd })).prs.filter((p) => !linked.includes(p.url));
		} catch (e) {
			this.error = ConnectError.from(e).rawMessage;
		}
	};
	async linkPr(url = this.prUrl) {
		const linked = this.got?.links.length ?? 0;
		if (!(await this.#act(() => issues.linkIssuePr({ id: this.id, url }), () => (this.got?.links.length ?? 0) > linked))) return;
		this.prUrl = '';
		this.linking = false;
	}
	prHref = (l: { url: string; repo: string; number: bigint }) => issuePrHref(l, (repo, n) => resolve('/pr/[owner]/[repo]/[index]', prParams(repo, n)), resolve('/local/pr'));

	archive = () => this.#act(() => issues.archiveIssue({ id: this.id }), () => !!this.issue?.archivedMs);
	unarchive = () => this.#act(() => issues.unarchiveIssue({ id: this.id }), () => !this.issue?.archivedMs);
	/** The window of the desktop app ignores browser downloads, so the markdown goes to the clipboard. */
	copyMarkdown = () => this.copy(this.got?.markdown ?? '');
	copy = async (text: string) => {
		this.error = '';
		try {
			await navigator.clipboard.writeText(text);
			this.copied = text;
			setTimeout(() => (this.copied = ''), 1500);
		} catch (e) {
			this.error = e instanceof Error ? e.message : String(e);
		}
	};
}
