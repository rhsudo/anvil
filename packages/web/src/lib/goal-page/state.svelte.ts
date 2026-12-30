// One goal's page (goals/group-sessions): what it reads and how often, what the reader does (start, continue, follow up,
// group done, stop, corrections, end), and what is picked on it. Anvil decides each; nothing here is optimistic. Both
// layouts draw it.
import { resolve } from '$app/paths';
import { page } from '$app/state';
import { ConnectError } from '@connectrpc/connect';
import type { Tone } from '@anvil/design-system';
import { untrack } from 'svelte';
import { agentChoices, loadAi } from '#lib/ai.svelte.ts';
import { goal, issue as issues, work } from '#lib/api.ts';
import { goalPhase } from '#lib/goalPhase.ts';
import { inboxList } from '#lib/inbox.svelte.ts';
import { proposals } from '#lib/issues.svelte.ts';
import { prParams } from '#lib/links.ts';
import { goalPrHref, prLabel } from '#lib/prLinks.ts';
import { QueuePlace } from '#lib/queuePlace.svelte.ts';
import { shown } from '#lib/shown.svelte.ts';
import { stallLabel } from '#lib/stall.ts';
import { Starter } from '#lib/starter.svelte.ts';
import { reviewWaitsFor, sessions, showInDock } from '#lib/terminals.svelte.ts';
import { GoalPhaseState, GoalPrs, GoalSetupBy, type GetGoalResponse, type GoalGroup } from '../../client/anvil/v1/goal_pb.ts';
import type { Issue } from '../../client/anvil/v1/issue_pb.ts';
import { kindsOf, openPrsOf } from './record.ts';
import { waitOf } from './wait.ts';

export const GROUP: Record<string, Tone> = { not_started: 'muted', running: 'info', closed: 'warn', done: 'ok', carried: 'muted' };

export const goalLink = (other: string) => `${resolve('/local/goal')}?id=${encodeURIComponent(other)}`;

/** Where a group's pull request opens in Anvil. */
export const prPage = (url: string) => goalPrHref(url, (repo, n) => resolve('/pr/[owner]/[repo]/[index]', prParams(repo, n)), resolve('/local/pr'));

/** Any group not done yet can be marked done: its work landed elsewhere, or it isn't needed. A closed group on an open PR
 * is done by that PR's merge. */
export const canBeDone = (x: GoalGroup) => x.state !== 'done' && x.state !== 'carried' && !(x.state === 'closed' && x.prOpen);

export class GoalPage {
	readonly id = $derived(page.url.searchParams.get('id') ?? '');
	got = $state<GetGoalResponse>();
	readonly g = $derived(this.got?.goal);
	/** An action's refusal; `unread` is why the last read failed, until one answers. */
	error = $state('');
	unread = $state('');
	busy = $state(false);
	/** The goal whose merge check runs; '' when none does. */
	checking = $state('');
	#asks = 0;
	#shown = 0;

	readonly waitsFor = $derived(reviewWaitsFor(this.id));
	/** The goal's states' tones and words for its Stats: setup, each group, waiting, done or ended. */
	readonly statTones = $derived(
		Object.fromEntries(
			(this.got?.stats?.totals ?? []).map((t): [string, Tone] => [
				t.state,
				t.state.startsWith('group ') ? 'info' : t.state === 'setup' ? 'warn' : t.state === 'done' ? 'open' : 'muted'
			])
		)
	);
	readonly statWords = $derived(Object.fromEntries((this.got?.stats?.totals ?? []).map((t) => [t.state, t.state[0].toUpperCase() + t.state.slice(1)])));

	/** The group the reader picked; until then the running one, else the next to start, else the last closed, else the last. */
	chosen = $state<number>();
	readonly pickedN = $derived.by(() => {
		const groups = this.got?.groups;
		return (
			this.chosen ??
			(groups?.find((x) => x.state === 'running') ?? groups?.find((x) => x.state === 'not_started') ?? groups?.findLast((x) => x.state === 'closed') ?? groups?.at(-1))?.n
		);
	});
	readonly picked = $derived(this.got?.groups.find((x) => x.n === this.pickedN));

	/** The record's kinds, and the one picked; Corrections come last. */
	readonly kinds = $derived(kindsOf(this.got?.stages ?? []));
	kind = $state('');
	readonly shownKind = $derived(this.kind || this.kinds[0] || 'corrections');
	/** Each kind's versions (plan 1 denied, plan 2 approved…); the latest shows until the reader picks another. */
	version = $state<Record<string, number>>({});
	readonly versions = $derived((this.got?.stages ?? []).filter((s) => s.stage === this.shownKind));
	readonly shownStage = $derived(this.versions[this.version[this.shownKind] ?? this.versions.length - 1]);

	/** The Corrections form shows when asked for. */
	adding = $state(false);
	correction = $state('');
	replaces = $state('');
	/** End goal here… opens its form. */
	ending = $state(false);
	reason = $state('');
	/** What End goal keeps: the groups that merged, and the pull requests still open. */
	readonly merged = $derived((this.got?.groups ?? []).filter((x) => x.state === 'done' && x.doneBy === 'merge'));
	readonly openPrs = $derived(openPrsOf(this.got?.groups ?? []));

	/** The inbox thread the goal waits on: the server's rule, the one goal_status uses. */
	readonly asked = $derived(this.got?.waitsOnThread ? inboxList.threads.find((t) => t.id === this.got?.waitsOnThread) : undefined);
	/** What the goal waits for, in the server's words: the page says nothing of its own about it. */
	readonly #phase = $derived(goalPhase(this.g?.phases ?? []));
	readonly says = $derived(this.#phase?.line ?? '');
	/** Set up by the repository session: no work session has a card beside it, so the waiting one is decided here. */
	readonly byRepository = $derived(this.g?.progress === 'setup' && this.g.setupBy === GoalSetupBy.REPOSITORY);
	readonly canEnd = $derived(this.g?.progress === 'ready' || this.g?.progress === 'setup_cancelled' || this.byRepository);
	/** What waits for the reader's decision, whichever of its sessions proposed it. */
	readonly proposal = $derived(proposals.list.find((p) => p.goalId === this.id));
	readonly card = $derived(this.byRepository ? this.proposal : undefined);
	/** The step a session stopped on, with what it asks. */
	readonly step = $derived(inboxList.steps.find((s) => s.goalId === this.id));
	/** Talked through: the repository session that proposed last, where the reader talks with it. */
	readonly talksWith = $derived(
		this.byRepository && this.g?.state === 'talking_it_through'
			? this.proposedBy((this.got?.stages ?? []).findLast((s) => ['interview', 'facts', 'plan'].includes(s.stage))?.json ?? '')
			: undefined
	);
	/** The session that sets it up, while one does: its own, or the repository's. */
	readonly setupSession = $derived(this.g?.progress === 'setup' ? this.g.sessionId || this.card?.sessionId || this.talksWith?.id : undefined);
	/** The goal's issue, followed live; a lane's goal has none. */
	issue = $state.raw<Issue>();
	readonly issueKey = $derived(this.issue?.key ?? '');
	readonly #issueId = $derived(this.g?.issueId ?? '');

	/** The group Start goal / Resume goal starts, as Anvil pushes it (the session's header offers the same one). */
	readonly startable = $derived(sessions.starts.find((x) => x.goalId === this.id));
	readonly next = $derived(this.got?.groups.find((x) => x.n === this.startable?.n));
	readonly verb = $derived(this.startable?.state === 'not_started' ? 'Start' : 'Resume');
	/** Every group's work is in: the goal's open PR (a closed group's) waits for the reader's review. */
	readonly ready = $derived.by(() => {
		const groups = this.got?.groups;
		return groups?.length && groups.every((x) => x.state === 'closed' || x.state === 'done' || x.state === 'carried') ? groups.findLast((x) => x.state === 'closed' && x.prOpen) : undefined;
	});
	/** A group waiting on its PR: its forge is asked again every minute until it merges. */
	readonly waiting = $derived(this.got?.groups.some((x) => x.state === 'closed' && x.prUrl) ?? false);
	readonly canFollowUp = $derived(this.g?.progress === 'ready' || this.g?.progress === 'done');
	/** A change reaches the groups not started; the others keep the PR they have. */
	readonly canPickPrs = $derived(this.g?.progress === 'ready' && !!this.got?.groups.some((x) => x.state === 'not_started'));
	/** Approved and not started: the work queue takes it, as it is when its turn comes. */
	readonly approved = $derived(this.g?.progress === 'ready' && !!this.got?.groups.every((x) => x.state === 'not_started'));
	/** Its issue is marked ready for work; a lane's goal needs no mark. */
	readonly marked = $derived(!!this.g?.laneId || !!this.issue?.ready);
	readonly queue = new QueuePlace(() => ({ issueId: this.g?.issueId ?? '', laneId: this.g?.laneId ?? 0n }));
	/** Its queue controls show, once its issue's mark is known. */
	readonly queueable = $derived(this.approved && (!!this.g?.laneId || !!this.issue));
	readonly #moving = $derived(this.g?.progress === 'setup' || this.g?.progress === 'ready');

	/** The CLI and model of a session Start or Continue makes, for this goal (`id`): until the reader picks, the
	 * goal's own; at Continue (its goal is over) the repository's default first. */
	#picks = $state<{ id: string; cli?: 'claude' | 'pi'; model?: string }>({ id: '' });
	readonly #pick = $derived(this.#picks.id === this.id ? this.#picks : { id: this.id });
	readonly #over = $derived(this.g?.progress === 'ended' || this.g?.progress === 'done');
	readonly #fresh = new Starter(() => (this.#over && this.g?.cwd) || '');
	readonly cli = $derived(this.#pick.cli ?? (this.#fresh.preset ? this.#fresh.cli : this.g?.kind === 'pi' ? 'pi' : 'claude'));
	readonly startModel = $derived(this.#pick.model ?? (this.g?.kind === 'pi' ? this.g.model : ''));
	readonly continueModel = $derived(this.#pick.model ?? this.#fresh.piModel);
	/** The CLI a start goes to while the goal's work session is live. */
	readonly liveCli = $derived(sessions.list.find((s) => s.id === this.g?.sessionId)?.kind ?? this.g?.kind ?? '');

	/** The phone picks the agent, its model with it, in a sheet: which one is open. */
	choosing = $state<'start' | 'continue' | ''>('');
	readonly #model = $derived(this.choosing === 'continue' ? this.continueModel : this.startModel);
	readonly agents = $derived(agentChoices(this.#model, this.#fresh.claudeModel));

	/** A silent model: the setup's, or a running group's (its review's). */
	readonly #stall = $derived.by(() => {
		const { g } = this;
		if (g?.stallSinceMs) return { words: stallLabel(false, g.stallSinceMs), sessionId: g.sessionId };
		const x = this.got?.groups.find((x) => x.stallSinceMs);
		if (!x) return;
		const review = x.stallReview && sessions.list.find((s) => s.purpose === 'review' && s.goalId === this.id && s.running);
		return { words: stallLabel(x.stallReview, x.stallSinceMs), sessionId: review ? review.id : x.sessionId };
	});
	/** The one thing the goal waits for, with its button; what it is doing when nothing does. */
	readonly wait = $derived.by(() => {
		const { g, next } = this;
		const phase = this.#phase;
		const over = g && ['ended', 'done', 'setup_cancelled', 'setup_failed'].includes(g.progress);
		return waitOf({
			card: this.proposal,
			step: this.step,
			thread: this.asked,
			next: next && { n: next.n, of: this.got!.groups.length, title: next.title, verb: this.verb },
			turn: !over && (phase?.state === GoalPhaseState.YOUR_TURN || phase?.state === GoalPhaseState.STOPPED) ? phase : undefined,
			stall: this.#stall,
			over: over ? { done: g.progress === 'done', continues: g.progress === 'done' || g.progress === 'ended', reason: g.endedReason } : undefined,
			says: this.says
		});
	});

	/** The text just copied, for a moment. */
	copied = $state('');

	constructor() {
		$effect(() => {
			if (!this.id) return;
			this.got = undefined;
			this.error = this.unread = '';
			// What was picked and typed was for the goal before.
			this.dropCorrection();
			this.ending = false;
			this.reason = this.choosing = this.kind = '';
			this.chosen = undefined;
			this.version = {};
			untrack(() => void this.#check());
		});
		// Read again when the inbox changes too: the thread the goal waits on is the server's (waitsOnThread).
		$effect(() => {
			if (this.id && inboxList.threads && !document.hidden) void this.#read();
		});
		$effect(() => {
			if (!this.waiting) return;
			const timer = setInterval(() => void this.#check(), 60_000);
			return () => clearInterval(timer);
		});
		$effect(() => {
			const id = this.#issueId;
			this.issue = undefined;
			if (!id) return;
			const stop = new AbortController();
			void this.#followIssue(id, stop.signal);
			return () => stop.abort();
		});
		// Until the goal is over: read again every 5 s, so its phase, a step's verify (Checking…), what the gate runs and their
		// results show as they happen. Not while the page is hidden; shown again, it reads at once.
		$effect(() => {
			if (!this.#moving) return;
			const tick = () => {
				if (!document.hidden) void this.#read();
			};
			const timer = setInterval(tick, 5_000);
			document.addEventListener('visibilitychange', tick);
			return () => {
				clearInterval(timer);
				document.removeEventListener('visibilitychange', tick);
			};
		});
	}

	/** Lost, it is asked for again: the page shows the last it had. */
	async #followIssue(id: string, signal: AbortSignal) {
		while (!signal.aborted) {
			try {
				for await (const r of issues.watchIssue({ id }, { signal })) this.issue = r.issue?.issue;
			} catch {
				if (!signal.aborted) await new Promise((r) => setTimeout(r, 2000));
			}
		}
	}
	/** The goal as Anvil's database has it: waits for no forge. An answer for a goal the page left, or older than the one
	 * it shows, is dropped. */
	async #read() {
		const at = this.id;
		const n = ++this.#asks;
		try {
			const r = await goal.getGoal({ id: at });
			if (at !== this.id || n < this.#shown) return;
			this.#shown = n;
			this.got = r;
			this.unread = '';
		} catch (e) {
			if (at === this.id) this.unread = ConnectError.from(e).rawMessage;
		}
	}
	/** Asks the forge whether its pull requests merged, however long that takes, then reads the goal again. */
	async #check() {
		const at = this.id;
		if (this.checking === at) return;
		this.checking = at;
		// A check that failed changed nothing; the next one asks again.
		await goal.checkGoalMerges({ id: at }).catch(() => {});
		if (this.checking === at) this.checking = '';
		if (at === this.id) await this.#read();
	}
	/** Whether Anvil took it. `shows`: what a stream brings, not the read. */
	async #act(call: () => Promise<unknown>, shows?: () => boolean) {
		if (this.busy) return false;
		const { id } = this;
		this.busy = true;
		this.error = '';
		try {
			await call();
		} catch (e) {
			this.error = ConnectError.from(e).rawMessage;
		}
		const took = !this.error;
		// After a refusal too: the page may be out of date (its session came back, say).
		await this.#read();
		if (took && shows) await shown(() => this.id !== id || shows());
		this.busy = false;
		return took;
	}

	/** What a closed group waits for, in words; `id` names it for the tests. */
	closedWords(x: GoalGroup): { text: string; warn?: boolean; id?: string } {
		if (x.prClosed) return { id: 'group-pr-closed', warn: true, text: 'Its PR was closed without a merge: nothing above it merges and no group starts until you reopen it. Group done gives it up: its commits land with the next PR.' };
		if (!x.prUrl) return { warn: true, text: "Nothing is merged: the next group starts on this group's branch." };
		if (!x.prOpen) return { warn: true, text: 'Its PR was closed without a merge: Group done ends the group.' };
		const at = this.got?.waitingPrs.indexOf(x.prUrl) ?? -1;
		if (at >= 0) return { id: 'group-waits', text: at ? `Its PR merges after ${prLabel(this.got!.waitingPrs[at - 1])}.` : 'Its PR is the next to merge, once its CI passed (checked every minute).' };
		if (this.g?.prs === GoalPrs.PER_GROUP) return { id: 'group-waits', text: "Its PR goes through its final gate next, in the goal's session." };
		return { text: `Its commits are on the goal's PR, waiting for your merge (checked every minute)${this.ready ? '.' : ". The next group starts in the goal's session, on the same branch."}` };
	}

	/** The session that proposed a version, while Anvil still lists it. */
	proposedBy(json: string) {
		const { session } = JSON.parse(json || '{}') as { session?: string };
		return sessions.list.find((x) => x.id === session);
	}

	/** What Continue as new goal says it starts. */
	continueLabel = (cli = this.cli) => this.#fresh.label(cli);
	pickCli = (cli: 'claude' | 'pi') => (this.#picks = { ...this.#pick, cli });
	pickModel = (model: string) => (this.#picks = { ...this.#pick, model });
	choose = (what: 'start' | 'continue') => {
		this.error = '';
		this.choosing = what;
		void loadAi();
	};
	/** The phone's pick, an agent and its model in one. */
	get agent() {
		return this.cli === 'pi' ? `pi ${this.#model}` : this.cli;
	}
	set agent(value: string) {
		this.#picks = value.startsWith('pi ') ? { id: this.id, cli: 'pi', model: value.slice(3) } : { ...this.#pick, cli: 'claude' };
	}
	continueGoal = () =>
		this.#act(async () => {
			const { id, cli } = this;
			const r = await goal.continueGoal({ id, kind: cli, model: cli === 'pi' ? this.continueModel : this.#fresh.claudeModel });
			showInDock(r.sessionId);
		});
	/** A follow-up from review: its own issue, queued next in this repository, as its own goal and PR. */
	followUp = () => this.#act(async () => showInDock((await work.followUp({ goalId: this.id })).sessionId));
	/** Starts group `n`: on the picked CLI and model when Anvil makes a session for it, else in the goal's live one. */
	startGroup = (n: number) =>
		this.#act(async () => {
			const starts = this.g?.startsSession;
			const r = await goal.startGroup({ goalId: this.id, n, kind: starts ? this.cli : this.liveCli, model: starts && this.cli === 'pi' ? this.startModel : undefined });
			showInDock(r.sessionId);
		}, () => this.startable?.n !== n);
	enqueue = (next: boolean) => this.#act(() => this.queue.add({ next }), () => this.queue.place >= 0);
	takeOut = () => this.#act(this.queue.remove, () => this.queue.place < 0);
	/** Only an issue marked ready for work can be queued. */
	markReady = (ready: boolean) => this.#act(() => issues.setIssueReady({ id: this.#issueId, ready }), () => this.marked === ready);
	groupDone = (n: number) => this.#act(() => goal.groupDone({ goalId: this.id, n }));
	stopFinish = () => this.#act(() => goal.stopFinish({ goalId: this.id }));
	/** A step was ticked: the page reads it. */
	ticked = () => this.#act(async () => {});
	setPrs = (prs: string) => this.#act(() => goal.setGoalPrs({ goalId: this.id, prs: Number(prs) }));

	acceptCorrection = (issueId: string) => this.#act(() => goal.acceptCorrection({ goalId: this.id, issueId }));
	async addCorrection() {
		if (await this.#act(() => goal.addCorrection({ id: this.id, text: this.correction, replaces: this.replaces }))) this.dropCorrection();
	}
	dropCorrection = () => {
		this.adding = false;
		this.correction = this.replaces = '';
	};

	toggleEnding = () => {
		this.ending = !this.ending;
		this.reason = '';
	};
	end = () => this.#act(() => goal.endGoal({ id: this.id, reason: this.reason }));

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
