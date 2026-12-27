<!--
	The Issues page, as a list by lane (tabs: Open, Ready for work, In progress, Done, Parked) or as a board, the reader's
	pick, remembered; each lane (or a lane's column) shows three cards, then three more or all. The board: every open issue on its way from inbox to review (issue → goal → groups → pull requests), placed
	by what Anvil recorded (lib/board.ts), never dragged. A card says where its work is and what waits on the reader; an
	issue filed on Forgejo before Anvil stopped filing links there. Its corrections are a count on it. Done
	issues are only in the list: its Done tab shows the last 14 days, the latest first, unless asked for all or searched,
	and a board search that matches some links there. An open idea is in the first column, parked issues wait behind the
	lane's "n parked", and a lane with nothing in a column is only its row. A card opens its goal, else its issue.
	Each repository folds, and in it each lane (Anvil's own, in the reader's order, empty ones too, no lane last); folds are
	remembered. A lane's row shows its goal's first line, done of total, its age and its lead time; its menu renames it,
	edits its goal or archives it, and it moves by drag or Alt+Up/Down. Archived lanes wait in a fold with Restore. In a
	column, what waits on the reader comes first, then by priority. The search filters every card and opens what it found.
	The type filter (bugs, work, ideas; none picked is all, remembered) narrows it all too, and hides the lanes it empties;
	a correction's own card and a goal without its issue show only with none picked.
	Two tabs across the top, the pick remembered: Initiatives is all of the above; Milestones draws the same cards with the
	milestones as the lanes, in one section for every repository, each card naming its repository and lane. A milestone's
	row shows its due day, and when it is overdue; its menu sets that instead of archiving.
	The Ready for work tab is the reader's to-do list, not lanes: what they can queue now (its count), what needs a goal
	first, and what is queued already, in the queue's order. Quiet mode, which hides goals, lists it by lane.
-->
<script lang="ts">
	import Title from '#lib/Title.svelte';
	import { onMount, tick } from 'svelte';
	import { resolve } from '$app/paths';
	import { page } from '$app/state';
	import { ConnectError } from '@connectrpc/connect';
	import { Banner, EmptyState, Icon, Menu, PRTabs, ProgressBar, SearchField, SegmentedControl, Toolbar, btn, input, paneTitle, pill, textarea, toneText, type Tone } from '@anvil/design-system';
	import { issue as issues, work } from '#lib/api.ts';
	import { agentLabel } from '#lib/agents.ts';
	import { WorkState, type Orchestration, type WorkItem, type WorkRepository } from '../../client/anvil/v1/work_pb.ts';
	import { NO_MILESTONE, dueDate, laneLine, laneOrder, matches, overdue, priorityRank, readyGroup, type Lane, type ReadyGroup } from '#lib/board.ts';
	import { board, boardCards, cardHref, followBoard, loadBoard, type Card as BoardCard } from '#lib/boardCards.svelte.ts';
	import { folderName, kindLabel } from '#lib/terminals.svelte.ts';
	import { compact, short } from '#lib/duration.ts';
	import { prParams } from '#lib/links.ts';
	import { goalPrHref, localPr, prHref, prLabel } from '#lib/prLinks.ts';
	import { assistant } from '#lib/mode.svelte.ts';
	import type { Lane as RepoLane } from '../../client/anvil/v1/issue_pb.ts';

	onMount(() => void loadBoard());
	// Orchestrate (issue b8edd650): the repositories whose session keeps the work queue filled, live.
	let orchestrations = $state<Orchestration[]>([]);
	/** Every repository's work queue, live; undefined until it is first read. */
	let queues = $state<WorkRepository[]>();
	let queueError = $state('');
	$effect(() => {
		const stop = new AbortController();
		void (async () => {
			while (!stop.signal.aborted) {
				try {
					for await (const r of work.watchWork({}, { signal: stop.signal })) {
						orchestrations = r.orchestrations;
						queues = r.repositories;
						queueError = '';
					}
				} catch (e) {
					if (stop.signal.aborted) return;
					queueError = ConnectError.from(e).rawMessage;
					await new Promise((r) => setTimeout(r, 2000));
				}
			}
		})();
		return () => stop.abort();
	});
	const orchestrating = (repo: string) => orchestrations.find((o) => o.cwd === repo);
	/** When the board was read: each card's time in its state counts to here. */
	const now = $derived(board.loaded ? Date.now() : 0);
	const error = $derived(board.error);
	const loaded = $derived(board.loaded);
	// The page's two groupings, remembered: each repository's lanes, or the milestones.
	const BY = 'anvil.issues.by';
	let by = $state('initiatives');
	onMount(() => {
		if (localStorage.getItem(BY) === 'milestones') by = 'milestones';
	});
	const setBy = (v: string) => localStorage.setItem(BY, v);
	const byMilestone = $derived(by === 'milestones');
	/** The one section the Milestones tab has, in a repository's place: never a path, so its keys are never a lane's. */
	const MILESTONES = 'Milestones';
	// A link to a repository's lane (#its path) or a milestone (#milestone-its id) arrives before the cards: scroll to it
	// once they are drawn.
	let jumped = false;
	$effect(() => {
		if (!loaded || jumped || !page.url.hash) return;
		jumped = true;
		const id = decodeURIComponent(page.url.hash.slice(1));
		const m = board.milestones.find((x) => `milestone-${x.id}` === id);
		// The tab that draws it, and every type for this visit: a remembered pick of either could hide it.
		by = m ? 'milestones' : 'initiatives';
		setBy(by);
		types = [];
		if (m) unfold(initiativeKey(MILESTONES, m.name));
		void tick().then(() => document.getElementById(id)?.scrollIntoView());
	});

	const DAY = 86_400_000;
	let allDone = $state(false);
	type Card = BoardCard & { place: string };
	/** On the Milestones tab a card's section and lane are the tab's and its milestone; `place` says its own. */
	const cards: Card[] = $derived(
		boardCards().map((c) => (byMilestone ? { ...c, repo: MILESTONES, initiative: c.milestone, place: `${folderName(c.repo)} · ${c.initiative}` } : { ...c, place: '' }))
	);

	const COLUMNS: { lane: Lane; title: string }[] = [
		{ lane: 'inbox', title: 'Inbox' },
		{ lane: 'shaping', title: 'Shaping' },
		{ lane: 'building', title: 'Building' },
		{ lane: 'review', title: 'In review' }
	];
	// Search: every word in the card's title, key, id, initiative, type or state.
	let query = $state('');
	// The type filter, remembered; none picked is every card.
	const TYPES = [
		{ id: 'bug', label: 'Bugs' },
		{ id: 'work', label: 'Work' },
		{ id: 'idea', label: 'Ideas' }
	];
	const TYPE_TONES: Record<string, Tone> = { bug: 'danger', work: 'info', idea: 'warn' };
	const PICKED = 'anvil.issues.types';
	let types = $state<string[]>([]);
	onMount(() => {
		const got = (localStorage.getItem(PICKED) ?? '').split(',');
		types = TYPES.map((t) => t.id).filter((t) => got.includes(t));
	});
	function setTypes(next: string[]) {
		types = next;
		localStorage.setItem(PICKED, next.join(','));
	}
	const pickedNames = $derived(TYPES.filter((t) => types.includes(t.id)).map((t) => t.label.toLowerCase()).join(' or '));
	// A card in an archived lane is hidden with its lane.
	const archivedLane = (c: Card) => lanesOf(c.repo).some((l) => l.archived && l.name === c.initiative);
	const shown = $derived(
		cards.filter((c) => !archivedLane(c) && (!types.length || types.includes(c.issue?.type ?? '')) && matches([c.title, c.issue?.key ?? '', c.key, c.initiative, c.place, c.issue?.type ?? '', c.issue?.state ?? '', c.priority], query))
	);
	// What waits on the reader first, then by priority, then the newest; done ones only the newest first.
	const inLane = (lane: Lane, repo?: string, initiative?: string) =>
		shown
			.filter(
				(c) =>
					c.lane === lane &&
					(repo === undefined || c.repo === repo) &&
					(initiative === undefined || c.initiative === initiative) &&
					(lane !== 'done' || allDone || !!query.trim() || Date.now() - c.updated < 14 * DAY)
			)
			.sort(
				(a, b) =>
					(lane === 'done' ? 0 : Number(!!b.needs) - Number(!!a.needs) || priorityRank(a.priority) - priorityRank(b.priority)) || b.updated - a.updated
			);
	/** An initiative's done cards older than 14 days: its own Show all counts only those. */
	const olderDone = (repo: string, initiative: string) =>
		shown.filter((c) => c.lane === 'done' && c.repo === repo && c.initiative === initiative && Date.now() - c.updated >= 14 * DAY).length;
	// A swimlane per repository, by name; in each, a group per lane, in the repository's order of lanes, no lane last.
	// A repository with lanes keeps its swimlane (not while searching), so its archived ones can be restored.
	const repos = $derived(
		[...new Set([...shown.map((c) => c.repo), ...(query.trim() ? [] : byMilestone ? [MILESTONES] : Object.keys(board.lanes).filter((r) => lanesOf(r).length))])]
			.filter((r) => !types.length || initiativesOf(r).length > 0)
			.sort((a, b) => folderName(a).localeCompare(folderName(b)))
	);
	// The issues' folders of a repository may differ (a worktree): their lanes are the same, so any one's order does.
	// The Milestones section's are the milestones: what a lane's row reads, with a due day, and never archived.
	type Group = Pick<RepoLane, 'id' | 'name' | 'goal' | 'done' | 'total'> & Partial<Pick<RepoLane, 'archived' | 'ageMs' | 'leadMs'>> & { due?: string };
	const lanesOf = (repo: string): Group[] => (repo === MILESTONES ? board.milestones : (board.lanes[repo] ?? []));
	const liveLanes = (repo: string) => lanesOf(repo).filter((l) => !l.archived);
	// Every shown lane, empty ones too (not while searching), then the cards' lanes it lacks, no lane last.
	const initiativesOf = (repo: string) =>
		[...new Set([...(query.trim() ? [] : liveLanes(repo).map((l) => l.name)), ...shown.filter((c) => c.repo === repo).map((c) => c.initiative)])]
			.sort(laneOrder(liveLanes(repo).map((l) => l.name), byMilestone ? NO_MILESTONE : undefined))
			// A list tab other than Open (Open too, with a type picked) shows only the lanes it has issues in; on Done, older
			// ones count, so the lane's Show all reaches them. The board, with a type picked: those with more than done ones.
			.filter((i) =>
				view === 'list'
					? (tab === 'open' && !types.length) || inTab(tabOf, repo, i).length > 0 || (tab === 'done' && olderDone(repo, i) > 0)
					: !types.length || shown.some((c) => c.repo === repo && c.initiative === i && c.lane !== 'done')
			);
	const archivedOf = (repo: string) => lanesOf(repo).filter((l) => l.archived);
	const laneNamed = (repo: string, name: string) => liveLanes(repo).find((l) => l.name === name);
	/** Open cards: not done, not parked. An initiative's count says how much is still to do. */
	const openIn = (repo: string, initiative: string) =>
		shown.filter((c) => c.repo === repo && c.initiative === initiative && c.lane !== 'done' && c.lane !== 'parked').length;

	// Folded projects and initiatives, kept across visits (view state, like the open tabs). A search opens everything it found.
	const FOLDED = 'anvil.board.folded';
	let folded = $state<string[]>([]);
	onMount(() => {
		try {
			const got: unknown = JSON.parse(localStorage.getItem(FOLDED) ?? '[]');
			if (Array.isArray(got)) folded = got.filter((k): k is string => typeof k === 'string');
		} catch {
			folded = [];
		}
	});
	/** The list keeps its folds per tab (Fold all on Open leaves Done as it was); the board has its own. */
	const scoped = (key: string) => (view === 'list' ? `${tab}\n${key}` : key);
	const isOpen = (key: string) => !!query.trim() || !folded.includes(scoped(key));
	const save = () => {
		try {
			localStorage.setItem(FOLDED, JSON.stringify(folded));
		} catch {
			// Storage full or off: the fold lasts this visit only.
		}
	};
	// The summary's click sets the fold itself (the browser's own toggle is cancelled), so the state is the one source.
	// A link in it still goes; a button in it doesn't fold.
	function flip(e: MouseEvent, key: string) {
		if ((e.target as Element).closest('a')) return;
		e.preventDefault();
		if ((e.target as Element).closest('button') || query.trim()) return;
		const k = scoped(key);
		folded = folded.includes(k) ? folded.filter((x) => x !== k) : [...folded, k];
		save();
	}
	const initiativeKey = (repo: string, initiative: string) => `${repo}\n${initiative}`;
	function foldAll(fold: boolean) {
		// This view's, and this grouping's: the other one keeps its folds.
		const mine = (k: string) =>
			(k.split('\n').at(-2) === MILESTONES) === byMilestone && (view === 'list' ? k.startsWith(`${tab}\n`) : !TABS.some((t) => k.startsWith(`${t.id}\n`)));
		folded = [...folded.filter((k) => !mine(k)), ...(fold ? repos.flatMap((r) => initiativesOf(r).map((i) => scoped(initiativeKey(r, i)))) : [])];
		save();
	}

	// Lane actions: each calls Anvil, then reads the board again; a refusal (a taken name, open issues)
	// shows in the banner.
	let laneBusy = $state(false);
	async function laneCall(call: () => Promise<unknown>) {
		let refused = '';
		laneBusy = true;
		try {
			await call();
			editing = undefined;
		} catch (e) {
			refused = ConnectError.from(e).rawMessage;
		}
		await loadBoard();
		laneBusy = false;
		// After the reload, which clears the banner.
		if (refused) board.error = refused;
	}
	/** The open editor: a new lane in a repository (or a new milestone), or one's name, goal or due day. */
	let editing = $state<{ repo: string; id?: bigint; what: 'new' | 'name' | 'goal' | 'due'; value: string }>();
	function saveEdit() {
		const e = editing;
		if (!e) return;
		if (e.repo === MILESTONES) {
			const { what, value } = e;
			void laneCall(() => (what === 'new' ? issues.createMilestone({ name: value }) : issues.updateMilestone({ id: e.id, change: { case: what, value } })));
		} else if (e.what === 'new') void laneCall(() => issues.createLane({ cwd: e.repo, name: e.value }));
		else if (e.what === 'name') void laneCall(() => issues.renameLane({ id: e.id, name: e.value }));
		else void laneCall(() => issues.setLaneGoal({ id: e.id, goal: e.value }));
	}
	const moveLane = (l: Group, position: number) =>
		laneCall(() => (byMilestone ? issues.updateMilestone({ id: l.id, change: { case: 'position', value: position } }) : issues.moveLane({ id: l.id, position })));
	let menuOpen = $state('');
	let menuAnchors = $state<Record<string, HTMLElement>>({});
	// The lane's editor is in its fold: editing unfolds it.
	function edit(next: NonNullable<typeof editing>, key: string) {
		editing = next;
		unfold(key);
	}
	function unfold(key: string) {
		folded = folded.filter((k) => k !== scoped(key));
		save();
	}
	const laneItems = (repo: string, l: Group, key: string) => [
		{ label: 'Rename', onselect: () => edit({ repo, id: l.id, what: 'name', value: l.name }, key) },
		{ label: 'Goal', onselect: () => edit({ repo, id: l.id, what: 'goal', value: l.goal }, key) },
		...(byMilestone
			? [
					{ label: 'Due date', onselect: () => edit({ repo, id: l.id, what: 'due', value: l.due ?? '' }, key) },
					...(l.due ? [{ label: 'Clear due date', onselect: () => void laneCall(() => issues.updateMilestone({ id: l.id, change: { case: 'due', value: '' } })) }] : [])
				]
			: [{ separator: true }, { label: 'Archive', hint: l.done < l.total ? `${l.total - l.done} open` : '', onselect: () => void laneCall(() => issues.archiveLane({ id: l.id })) }])
	];
	// Drag a lane's row onto another's to put it there; Alt+Up/Down moves it by one.
	let dragging = $state<Group>();
	function laneKey(e: KeyboardEvent, repo: string, l: Group) {
		if (!e.altKey || (e.key !== 'ArrowUp' && e.key !== 'ArrowDown')) return;
		e.preventDefault();
		const at = liveLanes(repo).findIndex((x) => x.id === l.id);
		void moveLane(l, Math.max(0, at + (e.key === 'ArrowUp' ? -1 : 1)));
	}
	function laneDrop(e: DragEvent, repo: string, onto: Group) {
		e.preventDefault();
		const l = dragging;
		dragging = undefined;
		if (!l || l.id === onto.id) return;
		void moveLane(l, liveLanes(repo).findIndex((x) => x.id === onto.id));
	}

	const STATE: Record<string, Tone> = { open: 'open', in_progress: 'info', closed: 'closed', parked: 'draft' };

	// Two views of the same cards of a list by lane, filtered by a tab, or the board's columns. Remembered.
	const VIEW = 'anvil.issues.view';
	let view = $state<'list' | 'board'>('list');
	onMount(() => {
		if (localStorage.getItem(VIEW) === 'board') view = 'board';
	});
	function setView(v: 'list' | 'board') {
		view = v;
		localStorage.setItem(VIEW, v);
	}
	/** The list's tabs: which of the board's columns each holds (Ready for work: open ones the reader marked ready). */
	const TABS: { id: string; label: string; lanes: Lane[]; ready?: boolean }[] = [
		{ id: 'open', label: 'Open', lanes: ['inbox', 'shaping', 'building', 'review'] },
		{ id: 'ready', label: 'Ready for work', lanes: ['inbox', 'shaping', 'building', 'review'], ready: true },
		{ id: 'progress', label: 'In progress', lanes: ['shaping', 'building', 'review'] },
		{ id: 'done', label: 'Done', lanes: ['done'] },
		{ id: 'parked', label: 'Parked', lanes: ['parked'] }
	];
	let tab = $state('open');
	const tabOf = $derived(TABS.find((t) => t.id === tab) ?? TABS[0]);
	// Ready for work: marked ready and not started yet (an issue in progress keeps its mark).
	const fits = (t: (typeof TABS)[number], c: { issue?: { ready: boolean; state: string } }) =>
		!t.ready || (!!c.issue?.ready && c.issue.state === 'open');
	/** Each queued or running issue's item, and its place among its repository's queued ones (1 is next, 0 running). */
	const queueItems = $derived(
		new Map(
			(queues ?? []).flatMap((q) => {
				const waiting = q.items.filter((i) => i.state === WorkState.QUEUED);
				return q.items
					.filter((i) => i.issueId && (i.state === WorkState.QUEUED || i.state === WorkState.RUNNING))
					.map((i): [string, { item: WorkItem; place: number }] => [i.issueId, { item: i, place: waiting.indexOf(i) + 1 }]);
			})
		)
	);
	// The board is read once; what moves an issue between the tab's groups reads it again.
	followBoard(() => queues && [...queueItems].map(([id, q]) => `${id} ${q.item.state}`).join('\n'));
	const READY: { id: ReadyGroup; title: string; none: string }[] = [
		{ id: 'queue', title: 'Ready to queue', none: 'Nothing waits for you to queue it.' },
		{ id: 'goal', title: 'Needs a goal first', none: 'Nothing waits for a goal.' },
		{ id: 'queued', title: 'Already queued', none: 'Nothing is queued.' }
	];
	const placeOf = (c: Card) => queueItems.get(c.issue?.id ?? '')?.place ?? 0;
	const readyIn = (group: ReadyGroup) =>
		shown
			.filter((c) => {
				const q = placeOf(c);
				return !!c.issue && readyGroup(c.issue, c.goal, q ? 'queued' : queueItems.has(c.issue.id) ? 'running' : undefined) === group;
			})
			.map((c) => ({ ...c, place: c.place || `${folderName(c.repo)} · ${c.initiative}` }))
			.sort((a, b) =>
				group === 'queued'
					? (a.issue?.cwd ?? '').localeCompare(b.issue?.cwd ?? '') || placeOf(a) - placeOf(b)
					: // Each one to queue is the reader's turn: there, priority alone orders them.
						(group === 'goal' && Number(!!b.needs) - Number(!!a.needs)) || priorityRank(a.priority) - priorityRank(b.priority) || b.updated - a.updated
			);
	const inTab = (t: (typeof TABS)[number], repo?: string, initiative?: string) =>
		t.lanes.flatMap((l) => inLane(l, repo, initiative)).filter((c) => fits(t, c));
	// A tab's count is every issue in it: Done's older ones too, which its lanes hide until Show all.
	const tabItems = $derived(
		TABS.map((t) => ({ id: t.id, label: t.label, count: t.ready && assistant() ? (queues ? readyIn('queue').length : 0) : shown.filter((c) => t.lanes.some((l) => l === c.lane) && fits(t, c)).length }))
	);
	const doneCount = $derived(tabItems.find((t) => t.id === 'done')?.count ?? 0);
	/** The board's four columns, even, each wide enough for a card: the board scrolls sideways when the window is narrower. */
	const columnsTemplate = 'repeat(4, minmax(280px, 1fr))';
	// Three cards a lane (a list lane, or a lane's column on the board) until the reader asks for more.
	const FIRST = 3;
	/** The lanes whose parked cards the reader opened on the board. */
	let openParked = $state<string[]>([]);
	let limits = $state<Record<string, number>>({});
	const limitOf = (key: string) => (query.trim() ? Infinity : (limits[key] ?? FIRST));
	const noun = $derived(byMilestone ? 'Milestone' : 'Lane');
	const phasePr = (url: string) =>
		goalPrHref(url, (repo, n) => resolve('/pr/[owner]/[repo]/[index]', prParams(repo, n)), resolve('/local/pr'));
	const href = (c: Card) => cardHref({ goal: resolve('/local/goal'), issue: resolve('/local/issue') }, c);

</script>

<Title page="Issues" />

{#snippet meta(c: Card)}
	<!-- One quiet line: its key, type, the goal's stage and groups, and what else it carries. -->
	<span class="flex min-w-0 flex-wrap items-center gap-x-2 gap-y-0.5 text-[12px] text-muted-foreground">
		{#if c.issue?.key}<span class="font-mono" data-testid="issue-key">{c.issue.key}</span>{/if}
		{#if c.place}<span data-testid="issue-place" title="Its repository and lane">{c.place}</span>{/if}
		{#if c.issue?.type}<span class="rounded-[var(--ds-radius)] border border-current px-1.5 py-0.5 text-[11px] leading-none font-medium {toneText(TYPE_TONES[c.issue.type])}" data-testid="issue-type">{c.issue.type}</span>{/if}
		{#if c.goal}
			<span class="inline-flex items-center gap-1 text-[var(--ds-brand)]"
				><Icon name="target" size={11} />goal{#if c.goal.progress !== 'ready'}&nbsp;· {c.goal.progress.replaceAll('_', ' ')}{/if}{#if c.groups.length}&nbsp;· {c.groups.filter((g) => g.state === 'done').length}/{c.groups.length} groups{/if}</span
			>
		{/if}
		{#if c.issue?.automated}<span class="text-[var(--ds-warning)]" data-testid="issue-automated" title="Anvil made this issue; only you groom it for work">automated</span>{/if}
		{#if c.issue?.ready}<span class="text-[var(--ds-success)]" title="Marked ready for work: it can be queued">ready</span>{/if}
		{#if c.corrections}<span>{c.corrections} {c.corrections === 1 ? 'correction' : 'corrections'}</span>{/if}
		{#if c.live}<span class="flex items-center gap-1"><i class="block size-[7px] rounded-full bg-[var(--ds-success)]"></i>session</span>{/if}
		{#if compact(c.goal?.stats ?? c.issue?.stats, now)}<span class="font-mono text-[11px]" data-testid="stats-line" title="Time in its current state, lead and cycle time">{compact(c.goal?.stats ?? c.issue?.stats, now)}</span>{/if}
	</span>
{/snippet}

{#snippet extras(c: Card)}
	<!-- Quiet mode: no goal group's PR, and no agent's ask (kept, and back in Assistant mode). -->
	{#each assistant() ? c.groups.filter((g) => g.prUrl && g.state !== 'done') : [] as g (g.n)}
		<!-- eslint-disable-next-line svelte/no-navigation-without-resolve -- Forgejo's page, outside Anvil -->
		{#if localPr(g.prUrl)}<a class="truncate text-[12px] text-muted-foreground underline" href={prHref(g.prUrl, resolve('/local/pr'))}>{prLabel(g.prUrl)} · group {g.n}: {g.title}</a>{:else}<a class="truncate text-[12px] text-muted-foreground underline" href={g.prUrl} target="_blank" rel="noreferrer">{prLabel(g.prUrl)} · group {g.n}: {g.title}</a>{/if}
	{/each}
	{#if c.phase}
		<p class="m-0 text-[12px] {c.needs ? 'text-primary' : 'text-muted-foreground'}" data-testid="card-phase">
			<!-- eslint-disable-next-line svelte/no-navigation-without-resolve -- phasePr resolves the route -->
			{#if c.phase.prUrl}<a class="underline" href={phasePr(c.phase.prUrl)}>{c.phase.line}</a>{:else}{c.phase.line}{/if}
		</p>
	{/if}
	{#if c.issue?.forgejoUrl}
		<!-- eslint-disable-next-line svelte/no-navigation-without-resolve -- Forgejo's page, outside Anvil -->
		<a class="text-[12px] text-muted-foreground underline" href={c.issue.forgejoUrl} target="_blank" rel="noreferrer">On Forgejo ↗</a>
	{/if}
{/snippet}

{#snippet card(c: Card)}
	<li
		class="grid min-w-0 gap-1.5 rounded-[var(--ds-radius)] border border-border bg-card p-2.5 [overflow-wrap:anywhere] {c.needs ? 'shadow-[inset_2px_0_0_var(--primary)]' : ''}"
		data-testid="board-card"
	>
		<!-- eslint-disable-next-line svelte/no-navigation-without-resolve -- href() resolves the route; only the query differs -->
		<a class="text-[13px] leading-snug font-medium text-foreground hover:underline" href={href(c)}>{c.title}</a>
		{@render meta(c)}
		{@render extras(c)}
	</li>
{/snippet}

{#snippet row(c: Card, group?: ReadyGroup)}
	<!-- The list's row: its state, its title over one quiet line, its age (in a Ready for work group, that group's next step); what waits on the reader marked at its left. -->
	<li class="grid grid-cols-[96px_minmax(0,1fr)_auto] items-start gap-x-4 border-b border-[var(--ds-line)] py-2.5 pr-3 pl-4 last:border-b-0 hover:bg-accent/40 {c.needs ? 'shadow-[inset_2px_0_0_var(--primary)]' : ''}" data-testid="board-card">
		<span class="pt-px">{#if c.issue?.state}<span class={pill(STATE[c.issue.state] ?? 'muted')}>{c.issue.state.replaceAll('_', ' ')}</span>{/if}</span>
		<span class="flex min-w-0 flex-col gap-1">
			<!-- eslint-disable-next-line svelte/no-navigation-without-resolve -- href() resolves the route; only the query differs -->
			<a class="text-[14px] leading-snug text-foreground hover:underline" href={href(c)}>{c.title}</a>
			{@render meta(c)}
			{@render extras(c)}
		</span>
		{#if group === 'queue'}{@render toQueue(c)}{:else if group === 'goal'}{@render toGoal(c)}{:else if group === 'queued'}{@render inQueue(c)}{:else}<span class="pt-0.5 text-[12px] whitespace-nowrap text-muted-foreground" title="Last change">{now ? short(now - c.updated) : ''}</span>{/if}
	</li>
{/snippet}

{#snippet toQueue(c: Card)}
	<!-- Only a ready issue queues: an approved goal whose issue isn't marked yet asks for the mark first. -->
	{@const id = c.issue?.id ?? ''}
	{#if c.issue?.ready}
		<button type="button" class={btn('secondary')} disabled={laneBusy} onclick={() => void laneCall(() => work.addWork({ issueId: id, oneShot: c.goal?.progress !== 'ready' }))}>{c.goal?.progress === 'ready' ? 'Queue' : 'Queue as one-shot'}</button>
	{:else}
		<button type="button" class={btn('secondary')} disabled={laneBusy} onclick={() => void laneCall(() => issues.setIssueReady({ id, ready: true }))}>Mark ready for work</button>
	{/if}
{/snippet}

{#snippet toGoal(c: Card)}
	<!-- Its page starts the setup, with the CLI the reader picks; one in setup is on its goal's page. -->
	{#if c.goal?.progress === 'setup'}
		<span class="pt-0.5 text-[12px] whitespace-nowrap text-muted-foreground">Being set up</span>
	{:else}
		<a class={btn('secondary')} href="{resolve('/local/issue')}?id={encodeURIComponent(c.issue?.id ?? '')}">Set up its goal</a>
	{/if}
{/snippet}

{#snippet inQueue(c: Card)}
	{@const q = queueItems.get(c.issue?.id ?? '')}
	<span class="flex flex-col items-end gap-1 text-[12px] whitespace-nowrap text-muted-foreground">
		<a class="hover:underline" href={resolve('/work')}>{q?.place === 1 ? 'Next' : `Number ${q?.place}`} in the queue</a>
		<!-- A goal runs with its own CLI; only a one-shot takes a picked agent, or the pool's turn. -->
		<span data-testid="queued-agent">{q && !q.item.oneShot ? kindLabel(c.goal?.kind ?? '') : q?.item.agent ? agentLabel(q.item.agent) : "No agent picked: the pool's turn"}</span>
	</span>
{/snippet}

{#snippet readyGroups()}
	{#each READY as g (g.id)}
		{@const list = readyIn(g.id)}
		<section class="mx-3 mt-2 overflow-hidden rounded-lg border border-border bg-card" aria-label={g.title}>
			<h2 class={paneTitle}>{g.title} <span class="text-[var(--ds-meta)]">{list.length}</span></h2>
			{#if list.length}
				<ul class="m-0 list-none pl-0">
					{#each list as c (c.key)}{@render row(c, g.id)}{/each}
				</ul>
			{:else}
				<p class="m-0 px-4 py-2.5 text-[13px] text-muted-foreground">{g.none}</p>
			{/if}
		</section>
	{/each}
{/snippet}

{#snippet more(key: string, total: number)}
	<!-- Three at first; then three more, or all. -->
	{#if total > limitOf(key)}
		<div class="flex items-center gap-3 px-2 pb-2 {view === 'list' ? 'pt-2 pl-4' : ''}">
			<button type="button" class={btn('ghost')} onclick={() => (limits = { ...limits, [key]: limitOf(key) + FIRST })}>Show {Math.min(FIRST, total - limitOf(key))} more</button>
			<button type="button" class="text-[12px] text-muted-foreground underline hover:text-foreground" onclick={() => (limits = { ...limits, [key]: Infinity })}>Show all ({total})</button>
		</div>
	{/if}
{/snippet}

{#snippet editor(repo: string, id?: bigint)}
	{#if editing && editing.repo === repo && editing.id === id}
		{@const e = editing}
		<form
			class="sticky left-0 flex w-[100cqw] items-start gap-2 bg-background py-2 pr-3 pl-6"
			data-testid="lane-editor"
			onsubmit={(ev) => {
				ev.preventDefault();
				saveEdit();
			}}
		>
			{#if e.what === 'goal'}
				<!-- svelte-ignore a11y_autofocus -->
				<textarea class="{textarea} w-[480px]" aria-label="{noun} goal (markdown)" bind:value={e.value} autofocus></textarea>
			{:else if e.what === 'due'}
				<!-- Required: a half-typed date reads as empty, and must not clear the day. The menu clears it. -->
				<!-- svelte-ignore a11y_autofocus -->
				<input class="{input} w-44" type="date" required aria-label="Due date" bind:value={e.value} autofocus />
			{:else}
				<!-- svelte-ignore a11y_autofocus -->
				<input class="{input} w-64" aria-label={e.what === 'new' ? `New ${noun.toLowerCase()} name` : `${noun} name`} bind:value={e.value} autofocus />
			{/if}
			<button type="submit" class={btn()} disabled={laneBusy}>Save</button>
			<button type="button" class={btn('ghost')} onclick={() => (editing = undefined)}>Cancel</button>
		</form>
	{/if}
{/snippet}

{#snippet groups(repo: string)}
	<!-- An initiative per group, folded on its name; its cards in the same four columns. -->
	{@render editor(repo)}
	{#each initiativesOf(repo) as initiative (initiative)}
		{@const key = initiativeKey(repo, initiative)}
		{@const l = laneNamed(repo, initiative)}
		<details
			open={isOpen(key)}
			class="group/initiative scroll-mt-[26px] {view === 'list' ? 'mx-3 mt-2 overflow-hidden rounded-lg border border-border bg-card' : 'border-b border-[var(--ds-line)] last:border-b-0'}"
			data-testid="initiative"
			id={l && byMilestone ? `milestone-${l.id}` : undefined}
		>
			<summary
				onclick={(e) => flip(e, key)}
				onkeydown={(e) => l && laneKey(e, repo, l)}
				draggable={!!l}
				ondragstart={() => (dragging = l)}
				ondragover={(e) => l && dragging && e.preventDefault()}
				ondrop={(e) => l && laneDrop(e, repo, l)}
				aria-keyshortcuts={l ? 'Alt+ArrowUp Alt+ArrowDown' : undefined}
				class="flex cursor-pointer list-none items-center gap-2 pr-3 hover:bg-muted [&::-webkit-details-marker]:hidden {view === 'list' ? 'h-10 bg-card pl-3 group-open/initiative:border-b group-open/initiative:border-[var(--ds-line)]' : 'sticky left-0 h-7 w-[100cqw] bg-background pl-6'}"
				data-testid="lane-row"
			>
				<Icon name="chevron-down" size={12} class="flex-none text-muted-foreground transition-transform group-[:not([open])]/initiative:-rotate-90" />
				{#if l && !byMilestone}
					<a class="font-sans text-[12px] font-medium text-foreground hover:underline" href="{resolve('/lane')}?id={l.id}" data-testid="lane-name">{initiative}</a>
				{:else}
					<span class="font-sans text-[12px] font-medium text-foreground" data-testid="lane-name">{initiative}</span>
				{/if}
				<span class="font-mono text-[11px] text-[var(--ds-meta)]" title="Open issues: not done or parked">{openIn(repo, initiative)} open</span>
				{#if view === 'board' && inLane('parked', repo, initiative).length}
					<button
						type="button"
						class="font-mono text-[11px] text-[var(--ds-meta)] underline-offset-2 hover:text-foreground hover:underline aria-expanded:text-foreground"
						aria-expanded={openParked.includes(key)}
						onclick={() => (openParked = openParked.includes(key) ? openParked.filter((k) => k !== key) : [...openParked, key])}
						>{inLane('parked', repo, initiative).length} parked</button
					>
				{/if}
				{#if l}
					{#if laneLine(l.goal)}<span class="min-w-0 truncate font-sans text-[12px] text-muted-foreground" data-testid="lane-goal" title={l.goal}>{laneLine(l.goal)}</span>{/if}
					<span class="ml-auto flex flex-none items-center gap-2 font-mono text-[11px] text-[var(--ds-meta)]">
						<span data-testid="lane-progress">{l.done} of {l.total}</span>
						<span class="w-20"><ProgressBar value={l.total ? (100 * l.done) / l.total : 0} label="{initiative}: {l.done} of {l.total} done" /></span>
						{#if l.due}<span class={l.done < l.total && overdue(l.due) ? toneText('danger') : ''} data-testid="milestone-due">{l.done < l.total && overdue(l.due) ? 'overdue, ' : ''}due {dueDate(l.due)}</span>{/if}
						{#if l.ageMs !== undefined}<span data-testid="lane-age" title="Since the lane was made">{short(Number(l.ageMs))} old</span>{/if}
						{#if l.leadMs}<span data-testid="lane-lead" title="From the lane's making to its last issue's close">lead {short(Number(l.leadMs))}</span>{/if}
						<button
							type="button"
							class={btn('ghost')}
							aria-haspopup="menu"
							aria-label="{noun} actions: {initiative}"
							bind:this={menuAnchors[key]}
							onclick={() => (menuOpen = key)}><Icon name="chevron-down" size={12} /></button
						>
					</span>
				{/if}
			</summary>
			{#if l}<Menu bind:open={() => menuOpen === key, (o) => (menuOpen = o ? key : '')} anchor={menuAnchors[key]} align="end" items={laneItems(repo, l, key)} />{/if}
			{#if l}{@render editor(repo, l.id)}{/if}
			{#if view === 'list'}
				{@const all = inTab(tabOf, repo, initiative)}
				{@const k = `${key}\n${tab}`}
				{#if all.length}
					<ul class="m-0 list-none pl-0" aria-label="{tabOf.label} · {folderName(repo)} · {initiative}">
						{#each all.slice(0, limitOf(k)) as c (c.key)}{@render row(c)}{/each}
					</ul>
					{@render more(k, all.length)}
				{/if}
				{#if tab === 'done' && !query.trim() && olderDone(repo, initiative)}
					<button type="button" class="{btn('ghost')} mb-2 ml-4" onclick={() => (allDone = !allDone)}>{allDone ? 'Last 14 days' : `Show all (${olderDone(repo, initiative)} older)`}</button>
				{/if}
			{:else}
			{#if openIn(repo, initiative)}
			<div class="grid" style:grid-template-columns={columnsTemplate}>
				{#each COLUMNS as col, i (col.lane)}
					{@const all = inLane(col.lane, repo, initiative)}
					{@const k = `${key}\n${col.lane}`}
					<section class="flex min-w-0 flex-col {i ? 'border-l border-[var(--ds-line)]' : ''}" aria-label="{col.title} · {folderName(repo)} · {initiative}">
						<ul class="m-0 grid list-none content-start gap-2 p-2">
							{#each all.slice(0, limitOf(k)) as c (c.key)}{@render card(c)}{/each}
						</ul>
						{@render more(k, all.length)}
					</section>
				{/each}
			</div>
			{/if}
			{@render parkedCards(repo, initiative, key)}
			{/if}
		</details>
	{/each}
{/snippet}

{#snippet parkedCards(repo: string, initiative: string, key: string)}
	<!-- A lane's parked cards, opened from its header's "n parked": three at first, like every lane. -->
	{@const list = inLane('parked', repo, initiative)}
	{#if openParked.includes(key) && list.length}
		<div class="border-t border-[var(--ds-line)]">
			<ul class="m-0 grid list-none grid-cols-[repeat(auto-fill,minmax(220px,1fr))] gap-2 p-3" aria-label="Parked · {folderName(repo)} · {initiative}">
				{#each list.slice(0, limitOf(`${key}\nparked`)) as c (c.key)}{@render card(c)}{/each}
			</ul>
			{@render more(`${key}\nparked`, list.length)}
		</div>
	{/if}
{/snippet}

<div class="grid h-full min-h-0 grid-cols-[minmax(0,1fr)] grid-rows-[auto_auto_minmax(0,1fr)]">
	<Toolbar title="Issues">
		<SearchField label="Search issues" placeholder="Search issues" width="280px" bind:value={query} />
		<div class="flex items-center gap-1" role="group" aria-label="Type">
			{#each TYPES as t (t.id)}
				<button type="button" class={btn('ghost')} aria-pressed={types.includes(t.id)} onclick={() => setTypes(types.includes(t.id) ? types.filter((x) => x !== t.id) : [...types, t.id])}>{t.label}</button>
			{/each}
		</div>
		<SegmentedControl label="View" items={[{ id: 'list', label: 'List' }, { id: 'board', label: 'Board' }]} value={view} onchange={(v: string) => setView(v === 'board' ? 'board' : 'list')} />
		<button type="button" class={btn('ghost')} onclick={() => foldAll(true)}>Fold all</button>
		<button type="button" class={btn('ghost')} onclick={() => foldAll(false)}>Unfold all</button>
	</Toolbar>
	<div>
		{#if error}<Banner tone="danger" icon="alert">{error}</Banner>{/if}
		{#if view === 'board' && query.trim() && doneCount}
			<!-- Done has no column: a search says what it found there, and goes to it. -->
			<button
				type="button"
				class="mx-3 my-2 text-[12px] text-muted-foreground underline hover:text-foreground"
				onclick={() => {
					setView('list');
					tab = 'done';
				}}>{doneCount} more in Done</button
			>
		{/if}
		<div class="px-3 pt-2"><PRTabs label="Group issues by" bind:value={by} items={[{ id: 'initiatives', label: 'Initiatives' }, { id: 'milestones', label: MILESTONES }]} onchange={setBy} /></div>
		{#if view === 'list'}<div class="px-3 pt-2"><PRTabs label="Issue states" bind:value={tab} items={tabItems} /></div>{/if}
	</div>
	<!-- Empty only when no section is drawn: the Milestones tab has its own with no issue at all. -->
	{#if view === 'list' && tab === 'ready' && assistant()}
		<div class="min-h-0 overflow-auto pb-3">
			{#if queueError}<Banner tone="danger" icon="alert">{queueError}</Banner>{/if}
			{#if loaded && queues}{@render readyGroups()}{/if}
		</div>
	{:else if loaded && !repos.length && types.length}
		<EmptyState title="No match" text="No {pickedNames} {view === 'list' ? `in ${tabOf.label}` : 'on the board'}{query.trim() ? ` matching “${query}”` : ''}.">
			<button type="button" class={btn()} onclick={() => setTypes([])}>Clear filter</button>
		</EmptyState>
	{:else if loaded && !repos.length && query.trim()}
		<EmptyState title="No match" text="No issue matches “{query}”." />
	{:else if loaded && !repos.length}
		<EmptyState title="None yet" text="Record an issue from Local (New issue), then set up a goal from its page." />
	{:else}
		<!-- The columns head the board once; each repository is a swimlane under them, folded on its name. -->
		<div class="@container min-h-0 overflow-auto">
			<div class={view === 'board' ? 'min-w-[1120px]' : 'pb-3'}>
				{#if view === 'board'}
					<div class="sticky top-0 z-[1] grid bg-background" style:grid-template-columns={columnsTemplate}>
						{#each COLUMNS as col, i (col.lane)}
							<h2 class="{paneTitle} {i ? 'border-l' : ''}">{col.title} <span class="text-[var(--ds-meta)]">{inLane(col.lane).length}</span></h2>
						{/each}
					</div>
				{/if}
				{#if byMilestone}
					{#each repos as repo (repo)}
						<div data-testid="swimlane" id={repo}>
							<div class="sticky left-0 flex h-8 w-[100cqw] items-center justify-end border-b border-[var(--ds-line)] bg-[var(--ds-panel)] px-3">
								<button type="button" class={btn('ghost')} onclick={() => (editing = { repo, what: 'new', value: '' })}>New milestone</button>
							</div>
							{@render groups(repo)}
						</div>
					{/each}
				{:else}
				{#each repos as repo (repo)}
					<!-- The raw path: the router decodes a link's #fragment before it looks the id up. -->
					<details
						open={isOpen(repo)}
						id={repo}
						class="group scroll-mt-[26px] border-b border-border"
						data-testid="swimlane"
					>
						<!-- As wide as the visible board and held at its left, so the chevron stays in view when the board scrolls sideways. -->
						<summary onclick={(e) => flip(e, repo)} class="sticky left-0 flex h-8 w-[100cqw] cursor-pointer list-none items-center gap-2.5 border-b border-[var(--ds-line)] bg-[var(--ds-panel)] px-3 hover:bg-muted [&::-webkit-details-marker]:hidden">
							<span class="font-sans text-[13px] font-medium text-foreground">{folderName(repo)}</span>
							<span class="min-w-0 truncate font-mono text-[12px] text-muted-foreground" title={repo}>{repo}</span>
							<span class="ml-auto flex flex-none items-center gap-2">
								<!-- Orchestrate is switched on the Work queue page. -->
								<button type="button" class={btn('ghost')} data-testid="new-lane" onclick={() => (editing = { repo, what: 'new', value: '' })}>New lane</button>
								{#if orchestrating(repo) && assistant()}
									<a class="font-mono text-[12px] text-muted-foreground hover:underline" data-testid="orchestrating" href="{resolve('/work')}#{encodeURIComponent(repo)}">Orchestrating</a>
								{/if}
							</span>
							<!-- Down while open, right while folded: the row says it folds. -->
							<Icon name="chevron-down" size={14} class="flex-none text-muted-foreground transition-transform group-[:not([open])]:-rotate-90" />
						</summary>
						{@render groups(repo)}
						{#if archivedOf(repo).length}
							{@const archived = archivedOf(repo)}
							<details class="border-t border-[var(--ds-line)]" data-testid="archived-lanes">
								<summary class="{paneTitle} sticky left-0 w-[100cqw] cursor-pointer border-b-0 pl-6">Archived <span class="text-[var(--ds-meta)]">{archived.length}</span></summary>
								<ul class="m-0 grid list-none gap-1 py-2 pr-3 pl-6">
									{#each archived as a (a.id)}
										<li class="flex items-center gap-2 font-sans text-[12px] text-muted-foreground" data-testid="archived-lane">
											<span class="text-foreground">{a.name}</span>
											<span class="font-mono text-[11px]">{a.done} of {a.total}</span>
											<button type="button" class={btn('ghost')} onclick={() => void laneCall(() => issues.restoreLane({ id: a.id }))}>Restore</button>
										</li>
									{/each}
								</ul>
							</details>
						{/if}
					</details>
				{/each}
				{/if}
			</div>
		</div>
	{/if}
</div>
