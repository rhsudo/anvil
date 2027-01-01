// The Issues page's behaviour, written once for both layouts (Desktop.svelte, Phone.svelte): which cards show and in what
// order, the search, the types, the folds, the tabs, the live work queue and every call to the server. The cards are
// ../boardCards.svelte.ts's.
import { onMount, tick } from 'svelte';
import { resolve } from '$app/paths';
import { page } from '$app/state';
import { ConnectError } from '@connectrpc/connect';
import type { Tone } from '@anvil/design-system';
import { issue as calls, work } from '#lib/api.ts';
import { runsOnLabel } from '#lib/agents.ts';
import { NO_MILESTONE, laneOrder, matches, priorityRank, readyGroup, type Lane, type ReadyGroup } from '#lib/board.ts';
import { board, boardCards, cardHref, followBoard, loadBoard, type Card as BoardCard } from '#lib/boardCards.svelte.ts';
import { prParams } from '#lib/links.ts';
import { assistant } from '#lib/mode.svelte.ts';
import { goalPrHref } from '#lib/prLinks.ts';
import { shown } from '#lib/shown.svelte.ts';
import { keepTyped, takeTyped } from '#lib/signIn.ts';
import { folderName, sessions } from '#lib/terminals.svelte.ts';
import type { Lane as RepoLane } from '../../client/anvil/v1/issue_pb.ts';
import { WorkState, type Orchestration, type WorkItem, type WorkRepository } from '../../client/anvil/v1/work_pb.ts';
import { freshReads, sessionMoves } from './freshReads.ts';

/** By milestone a card's section and lane are the page's and its milestone; `place` says its own. */
export type Card = BoardCard & { place: string };
/** A lane, or a milestone in its place: what a lane's row reads, with a due day, and completed instead of archived. */
export type Group = Pick<RepoLane, 'id' | 'name' | 'goal' | 'done' | 'total'> & Partial<Pick<RepoLane, 'archived' | 'ageMs' | 'leadMs'>> & { due?: string; completedMs?: bigint };
/** The open editor: a new lane in a repository (or a new milestone), or one's name, goal or due day. */
export type Edit = { repo: string; id?: bigint; what: 'new' | 'name' | 'goal' | 'due'; value: string };

/** The one section the milestones have, in a repository's place: never a path, so its keys are never a lane's. */
export const MILESTONES = 'Milestones';
export const GROUPINGS = [
	{ id: 'initiatives', label: 'Initiatives' },
	{ id: 'milestones', label: MILESTONES }
];
export const COLUMNS: { lane: Lane; title: string }[] = [
	{ lane: 'inbox', title: 'Inbox' },
	{ lane: 'shaping', title: 'Shaping' },
	{ lane: 'building', title: 'Building' },
	{ lane: 'review', title: 'In review' }
];
export const TYPES = [
	{ id: 'bug', label: 'Bugs' },
	{ id: 'work', label: 'Work' },
	{ id: 'idea', label: 'Ideas' }
];
export const TYPE_TONES: Record<string, Tone> = { bug: 'danger', work: 'info', idea: 'warn' };
export const STATE: Record<string, Tone> = { open: 'open', in_progress: 'info', closed: 'closed', parked: 'draft' };
export const READY: { id: ReadyGroup; title: string; none: string }[] = [
	{ id: 'queue', title: 'Ready to queue', none: 'Nothing waits for you to queue it.' },
	{ id: 'goal', title: 'Needs a goal first', none: 'Nothing waits for a goal.' },
	{ id: 'queued', title: 'Already queued', none: 'Nothing is queued.' }
];
/** The list's tabs: which of the board's columns each holds (Ready for work: open ones the reader marked ready). */
const TABS: { id: string; label: string; lanes: Lane[]; ready?: boolean }[] = [
	{ id: 'open', label: 'Open', lanes: ['inbox', 'shaping', 'building', 'review'] },
	{ id: 'ready', label: 'Ready for work', lanes: ['inbox', 'shaping', 'building', 'review'], ready: true },
	{ id: 'progress', label: 'In progress', lanes: ['shaping', 'building', 'review'] },
	{ id: 'done', label: 'Done', lanes: ['done'] },
	{ id: 'parked', label: 'Parked', lanes: ['parked'] }
];
/** Three cards a lane (a list lane, or a lane's column on the board) until the reader asks for more. */
export const FIRST = 3;
const DAY = 86_400_000;

// What the reader picked, kept across visits.
const BY = 'anvil.issues.by';
const PICKED = 'anvil.issues.types';
const FOLDED = 'anvil.board.folded';
const VIEW = 'anvil.issues.view';

function storedFolds(): string[] {
	try {
		const got: unknown = JSON.parse(localStorage.getItem(FOLDED) ?? '[]');
		return Array.isArray(got) ? got.filter((k): k is string => typeof k === 'string') : [];
	} catch {
		return [];
	}
}

/** The Completed section's own fold, beside its milestones' (their ids). */
const COMPLETED = 'completed';
/** Every issue of it closed (parked ones aside), not yet marked complete. An empty one isn't. */
export const finished = (l: Group | undefined) => !!l && !l.completedMs && l.total > 0 && l.done === l.total;
const unique = (all: string[]) => all.filter((x, i) => all.indexOf(x) === i);
/** Ready for work: marked ready and not started yet (an issue in progress keeps its mark). */
const fits = (t: (typeof TABS)[number], c: Card) => !t.ready || (!!c.issue?.ready && c.issue.state === 'open');
const lanesOf = (repo: string): Group[] => (repo === MILESTONES ? board.milestones : (board.lanes[repo] ?? []));
// A card in an archived lane is hidden with its lane.
const archivedLane = (c: Card) => lanesOf(c.repo).some((l) => l.archived && l.name === c.initiative);

/** The Issues page: create it as the page starts. It outlives a change of layout, with what was typed. */
export class IssuesPage {
	// Orchestrate (issue b8edd650): the repositories whose session keeps the work queue filled, live.
	#orchestrations = $state<Orchestration[]>([]);
	/** Every repository's work queue, live; undefined until it is first read. */
	queues = $state<WorkRepository[]>();
	queueError = $state('');

	/** When the board was read: each card's time in its state counts to here. */
	readonly now = $derived(board.loaded && board.issues ? Date.now() : 0);
	/** What Anvil refused: it stays through the board's own reads, until the next call or editor. */
	#refused = $state('');
	readonly error = $derived(this.#refused || board.error);
	readonly loaded = $derived(board.loaded);

	/** The page's grouping: each repository's lanes, or the milestones. */
	by = $state(localStorage.getItem(BY) === 'milestones' ? 'milestones' : 'initiatives');
	readonly byMilestone = $derived(this.by === 'milestones');
	readonly noun = $derived(this.byMilestone ? 'Milestone' : 'Lane');
	/** The type filter; none picked is every card. */
	types = $state((localStorage.getItem(PICKED) ?? '').split(',').filter((t) => TYPES.some((x) => x.id === t)));
	readonly pickedNames = $derived(TYPES.filter((t) => this.types.includes(t.id)).map((t) => t.label.toLowerCase()).join(' or '));
	/** Search: every word in the card's title, key, id, initiative, type or state. */
	query = $state('');
	/** Two views of the same cards: a list by lane, filtered by a tab, or the board's columns. */
	view = $state<'list' | 'board'>(localStorage.getItem(VIEW) === 'board' ? 'board' : 'list');
	tab = $state('open');
	readonly tabOf = $derived(TABS.find((t) => t.id === this.tab) ?? TABS[0]);
	/** The list shows Ready for work's own groups, not lanes. Quiet mode, which hides goals, lists it by lane. */
	readonly toDo = $derived(this.view === 'list' && this.tab === 'ready' && assistant());

	/** Done ones older than 14 days show too. */
	allDone = $state(false);
	/** Folded projects and initiatives (view state, like the open tabs). A search opens everything it found. */
	#folded = $state(storedFolds());
	/** What the reader opened in the Completed section, this visit: it and each milestone in it start folded. */
	#opened = $state<string[]>([]);
	/** The lanes whose parked cards the reader opened on the board. */
	openParked = $state<string[]>([]);
	/** How many cards a lane shows, by its key, once the reader asked for more. */
	limits = $state<Record<string, number>>({});

	/** The first whole read is in, the lanes and the goals' groups with it: what shows no longer jumps. */
	settled = $state(board.loaded);
	#fresh = freshReads(loadBoard);
	editing = $state<Edit>();
	busy = $state(false);

	readonly #cards: Card[] = $derived(
		boardCards().map((c) => (this.byMilestone ? { ...c, repo: MILESTONES, initiative: c.milestone, place: `${folderName(c.repo)} · ${c.initiative}` } : { ...c, place: '' }))
	);
	/** Every card the search and the types let through. */
	readonly #found = $derived(
		this.#cards.filter(
			(c) =>
				!archivedLane(c) &&
				(!this.types.length || this.types.includes(c.issue?.type ?? '')) &&
				matches([c.title, c.issue?.key ?? '', c.key, c.initiative, c.place, c.issue?.type ?? '', c.issue?.state ?? '', c.priority], this.query)
		)
	);
	/** Those of the working list: a completed milestone's are in its own section only. */
	readonly shown = $derived(this.#found.filter((c) => !this.byMilestone || !board.milestones.some((m) => m.completedMs && m.name === c.initiative)));
	/** The completed milestones, the latest first; with a search or a type picked, those with a match. */
	readonly completed: Group[] = $derived(
		this.byMilestone ? board.milestones.filter((m) => m.completedMs && ((!this.query.trim() && !this.types.length) || this.completedIn(m).length)) : []
	);
	/** The archived issues the search and the types let through. */
	readonly #archived = $derived(
		board.archived.filter((i) => (!this.types.length || this.types.includes(i.type)) && matches([i.title, i.key, i.id, i.lane, i.type, i.state, i.priority], this.query))
	);
	// A swimlane per repository, by name; in each, a group per lane, in the repository's order of lanes, no lane last.
	// A repository with lanes keeps its swimlane (not while searching), so its archived ones can be restored; one with
	// archived issues too, for their fold.
	// The issues' folders of a repository may differ (a worktree): their lanes are the same, so any one's order does.
	readonly repos = $derived(
		unique([...this.shown.map((c) => c.repo), ...(this.byMilestone ? [] : this.#archived.map((i) => i.cwd)), ...(this.query.trim() ? [] : this.byMilestone ? [MILESTONES] : Object.keys(board.lanes).filter((r) => lanesOf(r).length))])
			.filter((r) => !this.types.length || this.initiativesOf(r).length > 0)
			.sort((a, b) => folderName(a).localeCompare(folderName(b)))
	);
	/** Each queued or running issue's item, and its place among its repository's queued ones (1 is next, 0 running). */
	readonly #queueItems: Partial<Record<string, { item: WorkItem; place: number }>> = $derived(
		Object.fromEntries(
			(this.queues ?? []).flatMap((q) => {
				const waiting = q.items.filter((i) => i.state === WorkState.QUEUED);
				return q.items
					.filter((i) => i.issueId && (i.state === WorkState.QUEUED || i.state === WorkState.RUNNING))
					.map((i) => [i.issueId, { item: i, place: waiting.indexOf(i) + 1 }] as const);
			})
		)
	);
	/** A tab's count is every issue in it: Done's older ones too, which its lanes hide until Show all. */
	readonly tabItems = $derived(
		TABS.map((t) => ({
			id: t.id,
			label: t.label,
			count: t.ready && assistant() ? (this.queues ? this.readyIn('queue').length : 0) : this.shown.filter((c) => t.lanes.some((l) => l === c.lane) && fits(t, c)).length
		}))
	);
	readonly doneCount = $derived(this.tabItems.find((t) => t.id === 'done')?.count ?? 0);
	/** Why no section is drawn, once the board is read. The milestones have their own with no issue at all. */
	readonly empty = $derived.by(() => {
		if (!this.loaded || this.repos.length || this.completed.length || this.toDo) return undefined;
		const search = this.query.trim();
		if (this.types.length)
			return { title: 'No match', text: `No ${this.pickedNames} ${this.view === 'list' ? `in ${this.tabOf.label}` : 'on the board'}${search ? ` matching “${this.query}”` : ''}.` };
		if (search) return { title: 'No match', text: `No issue matches “${this.query}”.` };
		return { title: 'None yet', text: 'Record an issue from Local (New issue), then set up a goal from its page.' };
	});

	constructor() {
		const typed = takeTyped<(Omit<Edit, 'id'> & { id?: string }) | null>('issues');
		if (typed) this.editing = { ...typed, id: typed.id === undefined ? undefined : BigInt(typed.id) };
		keepTyped('issues', () => (this.editing ? { ...this.editing, id: this.editing.id?.toString() } : null));
		onMount(() => {
			void this.#fresh.own().then(() => (this.settled = true));
			return () => {
				this.#fresh.stop();
				// An editor left open goes with the page: only one a sign-in interrupts is kept.
				this.editing = undefined;
			};
		});
		$effect(() => {
			const stop = new AbortController();
			void this.#watchQueues(stop.signal);
			return () => stop.abort();
		});
		// A link to a repository's lane (#its path) or a milestone (#milestone-its id) arrives before the cards: scroll to it
		// once they are drawn.
		let jumped = false;
		$effect(() => {
			if (!this.loaded || jumped || !page.url.hash) return;
			jumped = true;
			const id = decodeURIComponent(page.url.hash.slice(1));
			const m = board.milestones.find((x) => `milestone-${x.id}` === id);
			// The grouping that draws it, and every type for this visit: a remembered pick of either could hide it.
			this.setBy(m ? 'milestones' : 'initiatives');
			this.types = [];
			if (m?.completedMs) this.#opened = [COMPLETED, String(m.id)];
			else if (m) this.unfold(this.key(MILESTONES, m.name));
			void tick().then(() => document.getElementById(id)?.scrollIntoView());
		});
		// What moves an issue between Ready for work's groups, and any session's start or stop, reads the board again.
		followBoard(
			() => this.queues && [...Object.entries(this.#queueItems).map(([id, q]) => `${id} ${q?.item.state}`), sessionMoves(sessions.list)].join('\n'),
			this.#fresh.again
		);
	}

	async #watchQueues(signal: AbortSignal) {
		while (!signal.aborted) {
			try {
				for await (const r of work.watchWork({}, { signal })) {
					this.#orchestrations = r.orchestrations;
					this.queues = r.repositories;
					this.queueError = '';
				}
			} catch (e) {
				if (signal.aborted) return;
				this.queueError = ConnectError.from(e).rawMessage;
				await new Promise((r) => setTimeout(r, 2000));
			}
		}
	}

	orchestrating(repo: string) {
		return assistant() && this.#orchestrations.some((o) => o.cwd === repo);
	}

	// What the reader picks.
	setBy(by: string) {
		this.by = by;
		localStorage.setItem(BY, by);
	}
	setView(view: string) {
		this.view = view === 'board' ? 'board' : 'list';
		localStorage.setItem(VIEW, this.view);
	}
	setTypes(next: string[]) {
		this.types = next;
		localStorage.setItem(PICKED, next.join(','));
	}
	toggleType(id: string) {
		this.setTypes(this.types.includes(id) ? this.types.filter((x) => x !== id) : [...this.types, id]);
	}
	/** Done and parked ones have no column: from the board, the list's tab shows them. */
	showIn(tab: 'done' | 'parked') {
		this.setView('list');
		this.tab = tab;
	}

	// The cards of a lane. What waits on the reader first, then by priority, then the newest; done ones only the newest first.
	inLane(lane: Lane, repo?: string, initiative?: string): Card[] {
		return this.shown
			.filter(
				(c) =>
					c.lane === lane &&
					(repo === undefined || c.repo === repo) &&
					(initiative === undefined || c.initiative === initiative) &&
					(lane !== 'done' || this.allDone || !!this.query.trim() || Date.now() - c.updated < 14 * DAY)
			)
			.sort(
				(a, b) =>
					(lane === 'done' ? 0 : Number(!!b.needs) - Number(!!a.needs) || priorityRank(a.priority) - priorityRank(b.priority)) || b.updated - a.updated
			);
	}
	/** The shown tab's cards of a lane. Open has a finished milestone's closed ones, so it never opens to nothing. */
	inTab(repo: string, initiative: string): Card[] {
		if (this.tab === 'open' && this.finishedIn(repo, initiative).length) return this.finishedIn(repo, initiative);
		return this.tabOf.lanes.flatMap((l) => this.inLane(l, repo, initiative)).filter((c) => fits(this.tabOf, c));
	}
	/** A finished milestone's closed cards, however old, the latest first; none for any other lane. */
	finishedIn(repo: string, initiative: string): Card[] {
		if (!this.byMilestone || !finished(this.laneNamed(repo, initiative))) return [];
		return this.shown.filter((c) => c.lane === 'done' && c.repo === repo && c.initiative === initiative).sort((a, b) => b.updated - a.updated);
	}
	/** A completed milestone's cards, however old: its closed ones, the latest first, then its parked ones. */
	completedIn(m: Group): Card[] {
		const parked = (c: Card) => Number(c.issue?.state === 'parked');
		return this.#found.filter((c) => c.initiative === m.name).sort((a, b) => parked(a) - parked(b) || b.updated - a.updated);
	}
	/** An initiative's done cards older than 14 days: its own Show all counts only those. */
	olderDone(repo: string, initiative: string) {
		return this.shown.filter((c) => c.lane === 'done' && c.repo === repo && c.initiative === initiative && Date.now() - c.updated >= 14 * DAY).length;
	}
	/** Open cards: not done, not parked. An initiative's count says how much is still to do. */
	openIn(repo: string, initiative: string) {
		return this.shown.filter((c) => c.repo === repo && c.initiative === initiative && c.lane !== 'done' && c.lane !== 'parked').length;
	}
	#placeOf(c: Card) {
		return this.#queueItems[c.issue?.id ?? '']?.place ?? 0;
	}
	readyIn(group: ReadyGroup): Card[] {
		return this.shown
			.filter((c) => {
				const q = this.#placeOf(c);
				return !!c.issue && readyGroup(c.issue, c.goal, q ? 'queued' : this.#queueItems[c.issue.id] ? 'running' : undefined) === group;
			})
			.map((c) => ({ ...c, place: c.place || `${folderName(c.repo)} · ${c.initiative}` }))
			.sort((a, b) =>
				group === 'queued'
					? (a.issue?.cwd ?? '').localeCompare(b.issue?.cwd ?? '') || this.#placeOf(a) - this.#placeOf(b)
					: // Each one to queue is the reader's turn: there, priority alone orders them.
						(group === 'goal' && Number(!!b.needs) - Number(!!a.needs)) || priorityRank(a.priority) - priorityRank(b.priority) || b.updated - a.updated
			);
	}
	/** A queued card's place, and the agent it runs with: its named one, the repository's default, its goal's, or the pool's turn. */
	queued(c: Card) {
		const q = this.#queueItems[c.issue?.id ?? ''];
		return {
			place: `${q?.place === 1 ? 'Next' : `Number ${q?.place}`} in the queue`,
			agent: q?.item.runsOn ? runsOnLabel(q.item) : "No agent picked: the pool's turn"
		};
	}

	// The lanes.
	liveLanes(repo: string) {
		return lanesOf(repo).filter((l) => !l.archived && !l.completedMs);
	}
	archivedIssues(repo: string) {
		return this.#archived.filter((i) => i.cwd === repo);
	}
	archivedOf(repo: string) {
		return lanesOf(repo).filter((l) => l.archived);
	}
	laneNamed(repo: string, name: string) {
		return this.liveLanes(repo).find((l) => l.name === name);
	}
	/** Every shown lane, empty ones too (not while searching), then the cards' lanes it lacks, no lane last. */
	initiativesOf(repo: string): string[] {
		const lanes = this.liveLanes(repo).map((l) => l.name);
		return (
			unique([...(this.query.trim() ? [] : lanes), ...this.shown.filter((c) => c.repo === repo).map((c) => c.initiative)])
				.sort(laneOrder(lanes, this.byMilestone ? NO_MILESTONE : undefined))
				// A list tab other than Open (Open too, with a type picked) shows only the lanes it has issues in; on Done, older
				// ones count, so the lane's Show all reaches them. The board, with a type picked: those with more than done ones, and finished milestones.
				.filter((i) =>
					this.view === 'list'
						? (this.tab === 'open' && !this.types.length) || this.inTab(repo, i).length > 0 || (this.tab === 'done' && this.olderDone(repo, i) > 0)
						: !this.types.length || this.shown.some((c) => c.repo === repo && c.initiative === i && c.lane !== 'done') || this.finishedIn(repo, i).length > 0
				)
		);
	}

	// Folds, and how much of a lane shows.
	key(repo: string, initiative: string) {
		return `${repo}\n${initiative}`;
	}
	/** The list keeps its folds per tab (Fold all on Open leaves Done as it was); the board has its own. */
	#scoped(key: string) {
		return this.view === 'list' ? `${this.tab}\n${key}` : key;
	}
	isOpen(key: string) {
		return !!this.query.trim() || !this.#folded.includes(this.#scoped(key));
	}
	#fold(next: string[]) {
		this.#folded = next;
		try {
			localStorage.setItem(FOLDED, JSON.stringify(next));
		} catch {
			// Storage full or off: the fold lasts this visit only.
		}
	}
	/** Folds or unfolds one; nothing while a search holds them all open. */
	flip(key: string) {
		if (this.query.trim()) return;
		const k = this.#scoped(key);
		this.#fold(this.#folded.includes(k) ? this.#folded.filter((x) => x !== k) : [...this.#folded, k]);
	}
	unfold(key: string) {
		this.#fold(this.#folded.filter((k) => k !== this.#scoped(key)));
	}
	/** A renamed lane keeps its folds, every tab's and the board's: they are kept by name. */
	#renameFolds(from: string, to: string) {
		const at = (key: string) => (k: string) => k === key || k.endsWith(`\n${key}`);
		const moved = this.#folded.filter(at(from)).map((k) => k.slice(0, -from.length) + to);
		// The old name's stay: its row shows until the board is read again.
		this.#fold([...this.#folded.filter((k) => !at(to)(k)), ...moved]);
	}
	/** The Completed section, or with `m` a milestone in it: a search opens what it found there too. */
	completedOpen(m?: Group) {
		return !!this.query.trim() || this.#opened.includes(m ? String(m.id) : COMPLETED);
	}
	flipCompleted(m?: Group) {
		if (this.query.trim()) return;
		const k = m ? String(m.id) : COMPLETED;
		this.#opened = this.#opened.includes(k) ? this.#opened.filter((x) => x !== k) : [...this.#opened, k];
	}
	foldAll(fold: boolean) {
		if (fold && this.byMilestone) this.#opened = [];
		// This view's, and this grouping's: the other one keeps its folds.
		const mine = (k: string) =>
			(k.split('\n').at(-2) === MILESTONES) === this.byMilestone &&
			(this.view === 'list' ? k.startsWith(`${this.tab}\n`) : !TABS.some((t) => k.startsWith(`${t.id}\n`)));
		this.#fold([
			...this.#folded.filter((k) => !mine(k)),
			...(fold ? this.repos.flatMap((r) => this.initiativesOf(r).map((i) => this.#scoped(this.key(r, i)))) : [])
		]);
	}
	limitOf(key: string) {
		return this.query.trim() ? Infinity : (this.limits[key] ?? FIRST);
	}
	showMore(key: string) {
		this.limits[key] = this.limitOf(key) + FIRST;
	}
	showAll(key: string) {
		this.limits[key] = Infinity;
	}
	toggleParked(key: string) {
		this.openParked = this.openParked.includes(key) ? this.openParked.filter((k) => k !== key) : [...this.openParked, key];
	}

	/** Calls Anvil, then reads the board again; a refusal (a taken name, open issues) is the page's error. */
	async #call(call: () => Promise<unknown>, shows?: () => boolean) {
		if (this.busy) return;
		this.#refused = '';
		this.busy = true;
		try {
			await call();
			if (shows) await shown(shows);
			this.editing = undefined;
		} catch (e) {
			this.#refused = ConnectError.from(e).rawMessage;
		}
		await this.#fresh.own();
		this.busy = false;
	}
	/** Opens the editor of a lane or a milestone. With `key`, unfolds that one: a new lane shows inside its repository. */
	edit(next: Edit, key?: string) {
		this.#refused = '';
		this.editing = next;
		if (key) this.unfold(key);
	}
	async save() {
		const e = this.editing;
		if (!e) return;
		const { id, what, value } = e;
		const old = what === 'name' ? this.liveLanes(e.repo).find((l) => l.id === id)?.name : undefined;
		return this.#call(async () => {
			if (e.repo === MILESTONES) await (what === 'new' ? calls.createMilestone({ name: value }) : calls.updateMilestone({ id, change: { case: what, value } }));
			else if (what === 'new') await calls.createLane({ cwd: e.repo, name: value });
			else await (what === 'name' ? calls.renameLane({ id, name: value }) : calls.setLaneGoal({ id, goal: value }));
			if (old !== undefined) this.#renameFolds(this.key(e.repo, old), this.key(e.repo, value.trim()));
		});
	}
	/** Puts a lane or a milestone at this place among the shown ones, from 0. */
	move(l: Group, position: number) {
		return this.#call(() =>
			this.byMilestone ? calls.updateMilestone({ id: l.id, change: { case: 'position', value: position } }) : calls.moveLane({ id: l.id, position })
		);
	}
	archive(l: Group) {
		return this.#call(() => calls.archiveLane({ id: l.id }));
	}
	restore(l: Group) {
		return this.#call(() => calls.restoreLane({ id: l.id }));
	}
	/** Marks a milestone complete; Anvil refuses while an issue in it is open, naming those. */
	complete(l: Group) {
		return this.#call(() => calls.updateMilestone({ id: l.id, change: { case: 'completed', value: true } }));
	}
	reopen(l: Group) {
		this.#opened = this.#opened.filter((k) => k !== String(l.id));
		return this.#call(() => calls.updateMilestone({ id: l.id, change: { case: 'completed', value: false } }));
	}
	cancelEdit() {
		this.#refused = '';
		this.editing = undefined;
	}
	clearDue(l: Group) {
		return this.#call(() => calls.updateMilestone({ id: l.id, change: { case: 'due', value: '' } }));
	}
	queue(c: Card) {
		return this.#call(() => work.addWork({ issueId: c.issue?.id ?? '', oneShot: c.goal?.progress !== 'ready' }), () => !!this.#queueItems[c.issue?.id ?? '']);
	}
	markReady(c: Card) {
		return this.#call(() => calls.setIssueReady({ id: c.issue?.id ?? '', ready: true }));
	}

	// Where a card leads.
	issueHref(id: string) {
		return `${resolve('/local/issue')}?id=${encodeURIComponent(id)}`;
	}
	href(c: Card) {
		return cardHref({ goal: resolve('/local/goal'), issue: resolve('/local/issue') }, c);
	}
	phasePr(url: string) {
		return goalPrHref(url, (repo, n) => resolve('/pr/[owner]/[repo]/[index]', prParams(repo, n)), resolve('/local/pr'));
	}
}
