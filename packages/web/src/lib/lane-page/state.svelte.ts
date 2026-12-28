// A lane's page (`?id=`), its behaviour written once for both layouts (Desktop.svelte, Phone.svelte): the lane as Anvil
// has it, with its goal, its issues and its progress, and every call to the server. Each action calls Anvil, then reads
// the lane again. Every number is Anvil's (anvil_core::lanes); the layouts only draw it.
import { onMount } from 'svelte';
import { resolve } from '$app/paths';
import { page } from '$app/state';
import { ConnectError } from '@connectrpc/connect';
import type { Tone } from '@anvil/design-system';
import { loadAi, piModels } from '#lib/ai.svelte.ts';
import { goal as goals, issue as issues, work } from '#lib/api.ts';
import { prParams } from '#lib/links.ts';
import { goalPrHref, issuePrHref } from '#lib/prLinks.ts';
import { keepTyped, takeTyped } from '#lib/signIn.ts';
import { showInDock } from '#lib/terminals.svelte.ts';
import type { GetLaneGoalResponse, Goal, LaneIssueMark } from '../../client/anvil/v1/goal_pb.ts';
import type { GetLaneResponse, Issue, Lane, LaneEvent, LanePerson } from '../../client/anvil/v1/issue_pb.ts';

/** The lane's state, as Anvil derives it from its issues. */
export const STATE: Record<string, Tone> = { planned: 'draft', active: 'info', done: 'merged', archived: 'closed' };
// The issue page's tones and words for issue states.
export const TONES: Record<string, Tone> = { open: 'muted', in_progress: 'warn', closed: 'open', parked: 'draft' };
export const WORDS: Record<string, string> = { open: 'Open', in_progress: 'In progress', closed: 'Closed', parked: 'Parked' };
const SECTIONS = [
	{ id: 'overview', label: 'Overview' },
	{ id: 'issues', label: 'Issues' },
	{ id: 'activity', label: 'Activity' },
	{ id: 'progress', label: 'Progress' }
];
/** A goal being set up or worked on. */
const LIVE = ['setup', 'ready'];
const MARK_WORDS: Record<string, string> = { covered: 'Covered', added_after: 'Added after', running_separately: 'Running separately' };
export const markText = (m: { mark: string; group: number; goalSlug: string }) =>
	m.mark === 'covered' ? `Covered · group ${m.group}` : m.mark === 'running_separately' ? `Running separately (${m.goalSlug})` : (MARK_WORDS[m.mark] ?? m.mark);

const named = (actor: string, ref: string) => (actor === 'reader' ? 'You' : actor === 'session' ? `Session ${ref.slice(0, 8)}` : ref);
export const personWho = (p: LanePerson) => named(p.actor, p.actorRef);
export const eventWho = (e: LaneEvent) => (e.event ? named(e.event.actor, e.event.actorRef) : '');

/** A lane's page: create it as the page starts. It outlives a change of layout, with what was typed. */
export class LanePage {
	readonly id = $derived(page.url.searchParams.get('id') ?? '');
	got = $state<GetLaneResponse>();
	readonly lane = $derived(this.got?.lane);
	/** The repository's other lanes, to move an issue to. */
	others = $state<Lane[]>([]);
	/** Every goal listed: an issue's own running ones show on its row. */
	live = $state<Goal[]>([]);
	/** The lane's own goal, with its groups and how it covers each issue. */
	laneGoal = $state<GetLaneGoalResponse>();
	readonly marks: Partial<Record<string, LaneIssueMark>> = $derived(Object.fromEntries((this.laneGoal?.marks ?? []).map((m) => [m.issueId, m])));
	error = $state('');
	readonly tabs = $derived(SECTIONS.map((t) => ({ ...t, count: { issues: this.got?.issues.length, activity: this.got?.events.length }[t.id] })));
	readonly #named = $derived(page.url.searchParams.get('tab'));
	/** The section that shows: the one the address names, as a phone's links do so that Back returns to it; the desktop sets it. */
	tab = $derived(SECTIONS.find((t) => t.id === this.#named)?.id ?? 'overview');

	readonly #ownGoals = $derived(this.live.filter((g) => String(g.laneId) === this.id));
	/** While the lane isn't archived and no goal of its own is being set up or worked on. */
	readonly canSetUp = $derived(!!this.lane && !this.lane.archived && !this.#ownGoals.some((g) => LIVE.includes(g.progress)));
	/** Once the lane's goal is ready (its plan approved); Anvil refuses a second add with its reason. */
	readonly canQueue = $derived(!!this.lane && !this.lane.archived && this.#ownGoals.some((g) => g.progress === 'ready'));
	cli = $state<'claude' | 'pi'>('claude');
	/** pi's model; empty is its default. */
	piModel = $state('');
	/** Every agent the phone offers, pi once for each model. */
	readonly agents = $derived([{ value: 'claude', label: 'Claude Code' }, ...piModels(this.piModel).map((m) => ({ value: `pi ${m.value}`, label: `pi · ${m.value || 'its default model'}` }))]);
	starting = $state(false);

	/** The goal's text while it is edited. */
	goalDraft = $state<string>();
	/** The burnup's day that shows its numbers, by its date, so a reload shows the new numbers for it. */
	shownMs = $state<bigint>();
	readonly shownDay = $derived(this.got?.progress?.burnup.find((d) => d.dayMs === this.shownMs));

	constructor() {
		const typed = takeTyped<{ id: string; goal: string }>('lane');
		if (typed?.id === this.id) this.goalDraft = typed.goal;
		keepTyped('lane', () => (this.goalDraft === undefined ? null : { id: this.id, goal: this.goalDraft }));
		// An editor left open goes with the page: only one a sign-in interrupts is kept.
		onMount(() => () => (this.goalDraft = undefined));
		$effect(() => {
			void this.id;
			void this.#load();
		});
	}

	async #load() {
		const { id } = this;
		if (!id) return;
		try {
			this.got = await issues.getLane({ id: BigInt(id) });
			const [lanes, all, mine] = await Promise.all([issues.listLanes({ cwd: this.got.path }), goals.listGoals({}), goals.getLaneGoal({ laneId: BigInt(id) })]);
			this.others = lanes.lanes.filter((l) => String(l.id) !== id);
			this.live = all.goals;
			this.laneGoal = mine;
		} catch (e) {
			this.error = ConnectError.from(e).rawMessage;
		}
	}

	/** Calls Anvil, then reads the lane again; a refusal stays. Whether Anvil took it. */
	async #act(call: () => Promise<unknown>) {
		this.error = '';
		let done = true;
		try {
			await call();
		} catch (e) {
			this.error = ConnectError.from(e).rawMessage;
			done = false;
		}
		await this.#load();
		return done;
	}

	/** The phone asks for the agent before it sets a goal up. */
	choosing = $state(false);
	choose = () => {
		this.error = '';
		this.choosing = true;
		void loadAi();
	};
	/** The phone's pick, an agent and its model in one. */
	get picked() {
		return this.cli === 'pi' ? `pi ${this.piModel}` : this.cli;
	}
	set picked(value: string) {
		[this.cli, this.piModel] = value.startsWith('pi ') ? ['pi', value.slice(3)] : ['claude', this.piModel];
	}
	setUpGoal = async () => {
		this.starting = true;
		const started = await this.#act(async () => {
			const r = await goals.startLaneSetup({ laneId: BigInt(this.id), kind: this.cli, model: this.cli === 'pi' ? this.piModel : '' });
			showInDock(r.sessionId);
		});
		if (started) this.choosing = false;
		this.starting = false;
	};
	addToQueue = () => this.#act(() => work.addWork({ laneId: BigInt(this.id) }));

	saveGoal = () =>
		this.#act(async () => {
			await issues.setLaneGoal({ id: BigInt(this.id), goal: this.goalDraft ?? '' });
			this.goalDraft = undefined;
		});
	/** Moves an issue to a lane; 0 is none. */
	move = (i: Issue, laneId: bigint) => this.#act(() => issues.setIssueLane({ id: i.id, laneId, priority: i.priority }));
	/** Adds one of the repository's open issues in no lane. */
	async add(id: string) {
		const i = this.got?.unlaned.find((x) => x.id === id);
		return !!i && this.move(i, BigInt(this.id));
	}

	// Where its links lead.
	#prPage = (repo: string, n: bigint) => resolve('/pr/[owner]/[repo]/[index]', prParams(repo, n));
	prHref = (l: { url: string; repo: string; number: bigint }) => issuePrHref(l, this.#prPage, resolve('/local/pr'));
	groupPr = (url: string) => goalPrHref(url, this.#prPage, resolve('/local/pr'));
}
