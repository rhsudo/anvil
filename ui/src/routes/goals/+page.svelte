<!--
	The Goals page as a board: every issue on its way from inbox to done (issue → goal → groups → pull requests), placed
	by what Anvil recorded (lib/board.ts), never dragged. A card says where its work is and what waits on the reader; a
	local issue is dashed and can be filed on Forgejo, a filed one links there. Its corrections are a count on it. Done
	shows the last 14 days unless asked for all; an open idea is in the first column, parked issues wait in a folded row. A card opens its goal,
	else its issue. An itsaplan issue (filed there, or assigned to the reader in a linked project) is solid and carries
	itsaplan's mark, its key and its column there; one Anvil has no issue for opens on itsaplan's page.
	Each repository folds, and in it each lane (Anvil's own, in the reader's order, empty ones too, no lane last); folds are
	remembered. A lane's row shows its goal's first line, done of total, its age and its lead time; its menu renames it,
	edits its goal or archives it, and it moves by drag or Alt+Up/Down. Archived lanes wait in a fold with Restore. In a
	column, what waits on the reader comes first, then by priority. The search filters every card and opens what it found.
-->
<script lang="ts">
	import { onMount, tick } from 'svelte';
	import { resolve } from '$app/paths';
	import { page } from '$app/state';
	import { ConnectError } from '@connectrpc/connect';
	import { Badge, Banner, EmptyState, Icon, Menu, ProgressBar, Toolbar, btn, input, paneTitle, textarea, type Tone } from '@anvil/design-system';
	import { issue as issues, work } from '#lib/api.ts';
	import type { Orchestration } from '../../client/anvil/v1/work_pb.ts';
	import { laneLine, laneOrder, matches, mayFile, priorityRank, type Lane } from '#lib/board.ts';
	import { board, boardCards, cardHref, loadBoard, type Card } from '#lib/boardCards.svelte.ts';
	import { folderName } from '#lib/terminals.svelte.ts';
	import { itsaplan } from '#lib/itsaplan.svelte.ts';
	import { compact, short } from '#lib/duration.ts';
	import { localPr, prHref } from '#lib/prLinks.ts';
	import type { Issue, Lane as RepoLane } from '../../client/anvil/v1/issue_pb.ts';

	onMount(() => void loadBoard());
	// Orchestrate (issue b8edd650): the repositories whose session keeps the work queue filled, live.
	let orchestrations = $state<Orchestration[]>([]);
	$effect(() => {
		const stop = new AbortController();
		void (async () => {
			while (!stop.signal.aborted) {
				try {
					for await (const r of work.watchWork({}, { signal: stop.signal })) orchestrations = r.orchestrations;
				} catch {
					if (stop.signal.aborted) return;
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
	// A link to a repository's lane (#its path) arrives before the cards: scroll to the lane once they are drawn.
	let jumped = false;
	$effect(() => {
		if (!loaded || jumped || !page.url.hash) return;
		jumped = true;
		const id = decodeURIComponent(page.url.hash.slice(1));
		void tick().then(() => document.getElementById(id)?.scrollIntoView());
	});

	const DAY = 86_400_000;
	let allDone = $state(false);
	const cards = $derived(boardCards());

	const COLUMNS: { lane: Lane; title: string }[] = [
		{ lane: 'inbox', title: 'Inbox' },
		{ lane: 'shaping', title: 'Shaping' },
		{ lane: 'building', title: 'Building' },
		{ lane: 'review', title: 'In review' },
		{ lane: 'done', title: 'Done' }
	];
	// Search: every word in the card's title, key, id, initiative, type or state.
	let query = $state('');
	// A card in an archived lane is hidden with its lane.
	const archivedLane = (c: Card) => lanesOf(c.repo).some((l) => l.archived && l.name === c.initiative);
	const shown = $derived(
		cards.filter((c) => !archivedLane(c) && matches([c.title, c.issue?.key ?? '', c.itsaplan?.key ?? '', c.key, c.initiative, c.issue?.type ?? '', c.issue?.state ?? '', c.priority], query))
	);
	// What waits on the reader first, then by priority, then the newest.
	const inLane = (lane: Lane, repo?: string, initiative?: string) =>
		shown
			.filter(
				(c) =>
					c.lane === lane &&
					(repo === undefined || c.repo === repo) &&
					(initiative === undefined || c.initiative === initiative) &&
					(lane !== 'done' || allDone || Date.now() - c.updated < 14 * DAY)
			)
			.sort((a, b) => Number(!!b.needs) - Number(!!a.needs) || priorityRank(a.priority) - priorityRank(b.priority) || b.updated - a.updated);
	/** An initiative's done cards older than 14 days: its own Show all counts only those. */
	const olderDone = (repo: string, initiative: string) =>
		shown.filter((c) => c.lane === 'done' && c.repo === repo && c.initiative === initiative && Date.now() - c.updated >= 14 * DAY).length;
	// A swimlane per repository, by name; in each, a group per lane, in the repository's order of lanes, no lane last.
	// A repository with lanes keeps its swimlane (not while searching), so its archived ones can be restored.
	const repos = $derived(
		[...new Set([...shown.map((c) => c.repo), ...(query.trim() ? [] : Object.keys(board.lanes).filter((r) => lanesOf(r).length))])].sort((a, b) =>
			folderName(a).localeCompare(folderName(b))
		)
	);
	// The issues' folders of a repository may differ (a worktree): their lanes are the same, so any one's order does.
	const lanesOf = (repo: string): RepoLane[] => board.lanes[repo] ?? [];
	const liveLanes = (repo: string) => lanesOf(repo).filter((l) => !l.archived);
	// Every shown lane, empty ones too (not while searching), then the cards' lanes it lacks, no lane last.
	const initiativesOf = (repo: string) =>
		[...new Set([...(query.trim() ? [] : liveLanes(repo).map((l) => l.name)), ...shown.filter((c) => c.repo === repo).map((c) => c.initiative)])].sort(
			laneOrder(liveLanes(repo).map((l) => l.name))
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
	const isOpen = (key: string) => !!query.trim() || !folded.includes(key);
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
		folded = folded.includes(key) ? folded.filter((k) => k !== key) : [...folded, key];
		save();
	}
	const initiativeKey = (repo: string, initiative: string) => `${repo}\n${initiative}`;
	function foldAll(fold: boolean) {
		folded = fold ? repos.flatMap((r) => initiativesOf(r).map((i) => initiativeKey(r, i))) : [];
		save();
	}

	// Lane actions: each calls Anvil, then reads the board again; a refusal (a taken name, open issues, itsaplan's words)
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
	/** The open editor: a new lane in a repository, or a lane's name or goal. */
	let editing = $state<{ repo: string; id?: bigint; what: 'new' | 'name' | 'goal'; value: string }>();
	function saveEdit() {
		const e = editing;
		if (!e) return;
		if (e.what === 'new') void laneCall(() => issues.createLane({ cwd: e.repo, name: e.value }));
		else if (e.what === 'name') void laneCall(() => issues.renameLane({ id: e.id, name: e.value }));
		else void laneCall(() => issues.setLaneGoal({ id: e.id, goal: e.value }));
	}
	const moveLane = (l: RepoLane, position: number) => laneCall(() => issues.moveLane({ id: l.id, position }));
	let menuOpen = $state('');
	let menuAnchors = $state<Record<string, HTMLElement>>({});
	// The lane's editor is in its fold: editing unfolds it.
	function edit(next: NonNullable<typeof editing>, key: string) {
		editing = next;
		folded = folded.filter((k) => k !== key);
		save();
	}
	const laneItems = (repo: string, l: RepoLane, key: string) => [
		{ label: 'Rename', onselect: () => edit({ repo, id: l.id, what: 'name', value: l.name }, key) },
		{ label: 'Goal', onselect: () => edit({ repo, id: l.id, what: 'goal', value: l.goal }, key) },
		{ separator: true },
		{ label: 'Archive', hint: l.done < l.total ? `${l.total - l.done} open` : '', onselect: () => void laneCall(() => issues.archiveLane({ id: l.id })) }
	];
	// Drag a lane's row onto another's to put it there; Alt+Up/Down moves it by one.
	let dragging = $state<RepoLane>();
	function laneKey(e: KeyboardEvent, repo: string, l: RepoLane) {
		if (!e.altKey || (e.key !== 'ArrowUp' && e.key !== 'ArrowDown')) return;
		e.preventDefault();
		const at = liveLanes(repo).findIndex((x) => x.id === l.id);
		void moveLane(l, Math.max(0, at + (e.key === 'ArrowUp' ? -1 : 1)));
	}
	function laneDrop(e: DragEvent, repo: string, onto: RepoLane) {
		e.preventDefault();
		const l = dragging;
		dragging = undefined;
		if (!l || l.id === onto.id) return;
		void moveLane(l, liveLanes(repo).findIndex((x) => x.id === onto.id));
	}

	const STATE: Record<string, Tone> = { open: 'open', in_progress: 'info', closed: 'closed', parked: 'draft' };
	const href = (c: Card) => cardHref({ goal: resolve('/local/goal'), issue: resolve('/local/issue'), itsaplan: resolve('/itsaplan/issue') }, c);

	let filing = $state('');
	async function file(i: Issue) {
		filing = i.id;
		board.error = '';
		try {
			const r = await issues.fileIssue({ id: i.id });
			const got = r.issue;
			if (got) board.issues = board.issues.map((x) => (x.id === i.id ? got : x));
		} catch (e) {
			board.error = ConnectError.from(e).rawMessage;
		} finally {
			filing = '';
		}
	}

	// Filing on itsaplan needs it signed in: linked but signed out, an issue is only kept in Anvil.
	const signedIn = $derived(mayFile(itsaplan.status));
	/** A repository's issues that File on itsaplan would file: kept in Anvil, not filed anywhere, not done. */
	const fileable = (repo: string): Issue[] =>
		cards.flatMap((c) =>
			signedIn &&
			c.repo === repo && c.lane !== 'done' && !c.itsaplan && c.issue && !c.issue.forgejoUrl && c.issue.itsaplanProject && (c.issue.progress === 'saved' || c.issue.progress === 'approved') ? [c.issue] : []
		);
	// File all: one confirmation for the count, then each issue in turn through the same File; stoppable between issues,
	// and an issue that fails is reported without stopping the rest.
	let asking = $state('');
	const bulk = $state({ repo: '', done: 0, total: 0, stop: false });
	async function fileAll(repo: string) {
		asking = '';
		const list = fileable(repo);
		Object.assign(bulk, { repo, done: 0, total: list.length, stop: false });
		board.error = '';
		const failed: string[] = [];
		for (const i of list) {
			if (bulk.stop) break;
			try {
				const got = (await issues.fileIssue({ id: i.id })).issue;
				if (got) board.issues = board.issues.map((x) => (x.id === i.id ? got : x));
			} catch (e) {
				failed.push(`${i.title}: ${ConnectError.from(e).rawMessage}`);
			}
			bulk.done++;
		}
		if (failed.length) board.error = `${failed.length} of ${bulk.total} not filed. ${failed.join(' · ')}`;
		bulk.repo = '';
	}
</script>

<svelte:head><title>Goals · Anvil</title></svelte:head>

{#snippet card(c: Card)}
	{@const filed = !!c.issue?.forgejoUrl || !!c.itsaplan}
	<li
		class="grid min-w-0 gap-1.5 rounded-[var(--ds-radius)] border bg-card p-2.5 [overflow-wrap:anywhere] {filed || !c.issue ? 'border-border' : 'border-dashed border-border'} {c.needs ? 'shadow-[inset_2px_0_0_var(--primary)]' : ''} {c.lane === 'done' ? 'opacity-70' : ''}"
		data-testid="board-card"
	>
		<!-- eslint-disable-next-line svelte/no-navigation-without-resolve -- href() resolves the route; only the query differs -->
		<a class="font-sans text-[13px] leading-snug font-medium text-foreground hover:underline" href={href(c)}>{c.title}</a>
		<!-- Goal or issue, first: a goal's card carries its icon and the brand colour, an issue's stays plain. -->
		<div class="flex flex-wrap items-center gap-1.5 font-mono text-[11px] text-muted-foreground">
			{#if c.goal}
				<span class="inline-flex items-center gap-1 rounded-[var(--ds-radius)] bg-[var(--ds-brand)]/15 px-1.5 font-medium uppercase tracking-[.06em] text-[var(--ds-brand)]"><Icon name="target" size={11} />Goal</span>
			{:else}
				<span class="inline-flex items-center gap-1 rounded-[var(--ds-radius)] border border-border px-1.5 uppercase tracking-[.06em]">Issue</span>
			{/if}
			{#if c.issue?.key}<span class="font-medium text-foreground" data-testid="issue-key">{c.issue.key}</span>{/if}
			{#if c.itsaplan}
				<a class="inline-flex items-center gap-1 hover:underline" href="{resolve('/itsaplan/issue')}?id={c.itsaplan.id}" data-testid="itsaplan-mark"
					><Icon name="panel" size={11} />itsaplan · {c.itsaplan.key}</a
				>
				{#if c.itsaplan.column}<Badge tone="info">{c.itsaplan.column}</Badge>{/if}
			{/if}
			{#if c.issue?.type}<span>{c.issue.type}</span>{/if}
			{#if c.goal && c.issue}<a class="text-[var(--ds-brand)] hover:underline" href="{resolve('/local/issue')}?id={encodeURIComponent(c.issue.id)}">Issue →</a>{/if}
			{#if c.issue?.state}<Badge tone={STATE[c.issue.state] ?? 'draft'}>{c.issue.state.replaceAll('_', ' ')}</Badge>{/if}
			{#if c.issue?.ready}<Badge tone="open" title="Marked ready for work: it can be queued">ready</Badge>{/if}
			{#if c.goal && c.goal.progress !== 'ready'}<Badge tone={c.goal.progress === 'done' ? 'merged' : c.goal.progress === 'setup' ? 'info' : 'draft'}>{c.goal.progress.replaceAll('_', ' ')}</Badge>{/if}
			{#if c.groups.length}<span title="Groups done">{c.groups.filter((g) => g.state === 'done').length}/{c.groups.length} groups</span>{/if}
			{#if c.corrections}<span>{c.corrections} {c.corrections === 1 ? 'correction' : 'corrections'}</span>{/if}
			{#if c.live}<span class="flex items-center gap-1"><i class="block size-[7px] rounded-full bg-[var(--ds-success)]"></i>session</span>{/if}
		</div>
		<!-- Its stats in one line: the goal's when it has one, else the issue's; the full section is a click away. -->
		{#if compact(c.goal?.stats ?? c.issue?.stats, now)}<span class="font-mono text-[11px] text-muted-foreground" data-testid="stats-line" title="Time in its current state, lead and cycle time">{compact(c.goal?.stats ?? c.issue?.stats, now)}</span>{/if}
		{#each c.groups.filter((g) => g.prUrl && g.state !== 'done') as g (g.n)}
			<!-- eslint-disable-next-line svelte/no-navigation-without-resolve -- Forgejo's page, outside Anvil -->
			{#if localPr(g.prUrl)}<a class="truncate font-mono text-[11px] text-muted-foreground underline" href={prHref(g.prUrl, resolve('/local/pr'))}>PR · group {g.n}: {g.title}</a>{:else}<a class="truncate font-mono text-[11px] text-muted-foreground underline" href={g.prUrl} target="_blank" rel="noreferrer">PR · group {g.n}: {g.title}</a>{/if}
		{/each}
		{#if c.needs}<p class="m-0 font-sans text-[12px] text-primary">{c.needs}</p>{/if}
		{#if c.issue}
			{@const i = c.issue}
			{#if i.forgejoUrl}
				<!-- eslint-disable-next-line svelte/no-navigation-without-resolve -- Forgejo's page, outside Anvil -->
				<a class="font-mono text-[11px] text-muted-foreground underline" href={i.forgejoUrl} target="_blank" rel="noreferrer">On Forgejo ↗</a>
			{:else if !filed && (i.forgejoRepo || (i.itsaplanProject && signedIn)) && (i.progress === 'saved' || i.progress === 'approved') && c.lane !== 'done'}
				<div class="flex items-center gap-2">
					<span class="font-mono text-[11px] whitespace-nowrap text-muted-foreground">local</span>
					<button type="button" class="{btn('ghost')} ml-auto whitespace-nowrap" disabled={!!filing || !!bulk.repo} onclick={() => file(i)}
						>{filing === i.id ? 'Filing…' : i.itsaplanProject ? 'File on itsaplan' : 'File on Forgejo'}</button
					>
				</div>
			{/if}
		{/if}
	</li>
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
				<textarea class="{textarea} w-[480px]" aria-label="Lane goal (markdown)" bind:value={e.value} autofocus></textarea>
			{:else}
				<!-- svelte-ignore a11y_autofocus -->
				<input class="{input} w-64" aria-label={e.what === 'new' ? 'New lane name' : 'Lane name'} bind:value={e.value} autofocus />
			{/if}
			<button type="submit" class={btn()} disabled={laneBusy}>Save</button>
			<button type="button" class={btn('ghost')} onclick={() => (editing = undefined)}>Cancel</button>
		</form>
	{/if}
{/snippet}

{#snippet fold(lane: Lane, title: string, repo: string, initiative: string)}
	{@const list = inLane(lane, repo, initiative)}
	{#if list.length}
		<details class="border-t border-[var(--ds-line)]">
			<summary class="{paneTitle} cursor-pointer border-b-0 pl-6">{title} <span class="text-[var(--ds-meta)]">{list.length}</span></summary>
			<ul class="m-0 grid list-none grid-cols-[repeat(auto-fill,minmax(220px,1fr))] gap-2 p-3" aria-label={title}>
				{#each list as c (c.key)}{@render card(c)}{/each}
			</ul>
		</details>
	{/if}
{/snippet}

<div class="grid h-full min-h-0 grid-cols-[minmax(0,1fr)] grid-rows-[auto_auto_minmax(0,1fr)]">
	<Toolbar title="Goals" sub="issue → goal → groups → pull requests">
		<input class="{input} w-64" type="search" placeholder="Search issues" aria-label="Search issues" bind:value={query} data-testid="board-search" />
		<button type="button" class={btn('ghost')} onclick={() => foldAll(true)}>Fold all</button>
		<button type="button" class={btn('ghost')} onclick={() => foldAll(false)}>Unfold all</button>
	</Toolbar>
	<div>{#if error}<Banner tone="danger" icon="alert">{error}</Banner>{/if}</div>
	{#if loaded && !cards.length}
		<EmptyState title="None yet" text="Record an issue from Local (New issue), then set up a goal from its page." />
	{:else if loaded && !shown.length}
		<EmptyState title="No match" text="No issue matches “{query}”." />
	{:else}
		<!-- The columns head the board once; each repository is a swimlane under them, folded on its name. -->
		<div class="@container min-h-0 overflow-auto">
			<div class="min-w-[1000px]">
				<div class="sticky top-0 z-[1] grid grid-cols-5 bg-background">
					{#each COLUMNS as col, i (col.lane)}
						<h2 class="{paneTitle} {i ? 'border-l' : ''}">{col.title} <span class="text-[var(--ds-meta)]">{inLane(col.lane).length}</span></h2>
					{/each}
				</div>
				{#each repos as repo (repo)}
					{@const n = fileable(repo).length}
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
								{#if orchestrating(repo)}
									<a class="font-mono text-[12px] text-muted-foreground hover:underline" data-testid="orchestrating" href="{resolve('/work')}#{encodeURIComponent(repo)}">Orchestrating</a>
								{/if}
								{#if bulk.repo === repo}
									<span class="font-mono text-[12px] text-muted-foreground" data-testid="file-all-progress">Filing {bulk.done} of {bulk.total} on itsaplan</span>
									<button type="button" class={btn('ghost')} disabled={bulk.stop} onclick={() => (bulk.stop = true)}>{bulk.stop ? 'Stopping…' : 'Stop'}</button>
								{:else if asking === repo}
									<span class="font-sans text-[12px] text-foreground">File {n} {n === 1 ? 'issue' : 'issues'} on itsaplan, with their comments?</span>
									<button type="button" class={btn()} onclick={() => void fileAll(repo)}>File {n}</button>
									<button type="button" class={btn('ghost')} onclick={() => (asking = '')}>Cancel</button>
								{:else if n > 1}
									<button type="button" class={btn('ghost')} disabled={!!bulk.repo || !!filing} onclick={() => (asking = repo)}>File all on itsaplan ({n})</button>
								{/if}
							</span>
							<!-- Down while open, right while folded: the row says it folds. -->
							<Icon name="chevron-down" size={14} class="flex-none text-muted-foreground transition-transform group-[:not([open])]:-rotate-90" />
						</summary>
						<!-- An initiative per group, folded on its name; its cards in the same five columns. -->
						{@render editor(repo)}
						{#each initiativesOf(repo) as initiative (initiative)}
							{@const key = initiativeKey(repo, initiative)}
							{@const l = laneNamed(repo, initiative)}
							<details open={isOpen(key)} class="group/initiative border-b border-[var(--ds-line)] last:border-b-0" data-testid="initiative">
								<summary
									onclick={(e) => flip(e, key)}
									onkeydown={(e) => l && laneKey(e, repo, l)}
									draggable={!!l}
									ondragstart={() => (dragging = l)}
									ondragover={(e) => l && dragging && e.preventDefault()}
									ondrop={(e) => l && laneDrop(e, repo, l)}
									aria-keyshortcuts={l ? 'Alt+ArrowUp Alt+ArrowDown' : undefined}
									class="sticky left-0 flex h-7 w-[100cqw] cursor-pointer list-none items-center gap-2 bg-background pr-3 pl-6 hover:bg-muted [&::-webkit-details-marker]:hidden"
									data-testid="lane-row"
								>
									<Icon name="chevron-down" size={12} class="flex-none text-muted-foreground transition-transform group-[:not([open])]/initiative:-rotate-90" />
									{#if l}
										<a class="font-sans text-[12px] font-medium text-foreground hover:underline" href="{resolve('/lane')}?id={l.id}" data-testid="lane-name">{initiative}</a>
									{:else}
										<span class="font-sans text-[12px] font-medium text-foreground" data-testid="lane-name">{initiative}</span>
									{/if}
									<span class="font-mono text-[11px] text-[var(--ds-meta)]" title="Open issues: not done or parked">{openIn(repo, initiative)} open</span>
									{#if l}
										{#if laneLine(l.goal)}<span class="min-w-0 truncate font-sans text-[12px] text-muted-foreground" data-testid="lane-goal" title={l.goal}>{laneLine(l.goal)}</span>{/if}
										<span class="ml-auto flex flex-none items-center gap-2 font-mono text-[11px] text-[var(--ds-meta)]">
											<span data-testid="lane-progress">{l.done} of {l.total}</span>
											<span class="w-20"><ProgressBar value={l.total ? (100 * l.done) / l.total : 0} label="{initiative}: {l.done} of {l.total} done" /></span>
											<span data-testid="lane-age" title="Since the lane was made">{short(Number(l.ageMs))} old</span>
											{#if l.leadMs > 0n}<span data-testid="lane-lead" title="From the lane's making to its last issue's close">lead {short(Number(l.leadMs))}</span>{/if}
											<button
												type="button"
												class={btn('ghost')}
												aria-haspopup="menu"
												aria-label="Lane actions: {initiative}"
												bind:this={menuAnchors[key]}
												onclick={() => (menuOpen = key)}><Icon name="chevron-down" size={12} /></button
											>
										</span>
									{/if}
								</summary>
								{#if l}<Menu bind:open={() => menuOpen === key, (o) => (menuOpen = o ? key : '')} anchor={menuAnchors[key]} align="end" items={laneItems(repo, l, key)} />{/if}
								{#if l}{@render editor(repo, l.id)}{/if}
								<div class="grid grid-cols-5">
									{#each COLUMNS as col, i (col.lane)}
										<section class="flex min-w-0 flex-col {i ? 'border-l border-[var(--ds-line)]' : ''}" aria-label="{col.title} · {folderName(repo)} · {initiative}">
											<ul class="m-0 grid list-none content-start gap-2 p-2">
												{#each inLane(col.lane, repo, initiative) as c (c.key)}{@render card(c)}{/each}
											</ul>
											{#if col.lane === 'done' && olderDone(repo, initiative)}
												<button type="button" class="{btn('ghost')} mx-2 mb-2 self-start" onclick={() => (allDone = !allDone)}
													>{allDone ? 'Last 14 days' : `Show all (${olderDone(repo, initiative)} older)`}</button
												>
											{/if}
										</section>
									{/each}
								</div>
								{@render fold('parked', 'Parked', repo, initiative)}
							</details>
						{/each}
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
			</div>
		</div>
	{/if}
</div>
