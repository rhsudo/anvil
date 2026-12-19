<!--
	The Overview: a dashboard of everything worth seeing in Anvil, each item one click from its place. Top to bottom: the
	Briefing, the PR lane counts, the tiles, Active work, what waits on the reader with the sessions and starred
	repositories, the charts, recent issues beside the activity feed, then the pull request lanes. The server counts
	every number (OverviewService.WatchStats); the page only narrows the lists it holds to the chosen repository.
-->
<script lang="ts">
	import { onMount } from 'svelte';
	import { goto } from '$app/navigation';
	import { resolve } from '$app/paths';
	import { ConnectError } from '@connectrpc/connect';
	import { Icon, Menu, OverviewLanes, PaneTitle, SelectField, Toolbar, Banner, type LaneData } from '@anvil/design-system';
	import { local, queue } from '#lib/api.ts';
	import { board, boardCards, cardHref, loadBoard } from '#lib/boardCards.svelte.ts';
	import { proposals } from '#lib/issues.svelte.ts';
	import { folderName, sessionName, sessionPlace, sessions, showInDock } from '#lib/terminals.svelte.ts';
	import { starred } from '#lib/starred.svelte.ts';
	import type { LocalRepo } from '../../client/anvil/v1/local_pb.ts';
	import { failures, hidden, store, watchQueue } from '#lib/queue.svelte.ts';
	import SyncLine from '#lib/SyncLine.svelte';
	import AdapterHint from '#lib/AdapterHint.svelte';
	import { forgejo, loadForgejo } from '#lib/forgejo.svelte.ts';
	import DailyBriefing from '#lib/DailyBriefing.svelte';
	import { assistant } from '#lib/mode.svelte.ts';
	import SnoozeMenu from '#lib/SnoozeMenu.svelte';
	import QuickMerge from '#lib/QuickMerge.svelte';
	import { localPrQuery, prParams } from '#lib/links.ts';
	import { overviewRow } from '#lib/overviewRows.ts';
	import type { OverviewLane, OverviewRow } from '../../client/anvil/v1/queue_pb.ts';
	import { setRepo, stats, watchStats } from '#lib/stats.svelte.ts';
	import { inRepo, prRowInRepo } from '#lib/overview.ts';
	import Tiles from '#lib/overview/Tiles.svelte';
	import ActiveWork from '#lib/overview/ActiveWork.svelte';
	import Charts from '#lib/overview/Charts.svelte';
	import RecentActivity from '#lib/overview/RecentActivity.svelte';

	// The dashboard's numbers: one stream, for the chosen repository (kept across reloads by the store).
	onMount(() => {
		const abort = new AbortController();
		void watchStats(abort.signal);
		return () => abort.abort();
	});
	const d = $derived(stats.latest);
	const filter = $derived(stats.repo);
	const forge = $derived(d?.repositories.find((r) => r.path === filter)?.forge ?? '');
	const repoOptions = $derived([
		{ value: '', label: 'All repositories' },
		...(d?.repositories ?? []).map((r) => ({ value: r.path, label: r.name, title: r.path }))
	]);
	// For "for how long" and "ago": the minute is enough.
	let nowMs = $state(Date.now());
	onMount(() => {
		const t = setInterval(() => (nowMs = Date.now()), 60_000);
		return () => clearInterval(t);
	});

	// Local work: the board's cards, the repositories.
	let repos = $state<LocalRepo[]>([]);
	onMount(() => {
		void loadBoard();
		void loadForgejo();
		local.getLocal({}).then((r) => (repos = r.repos), () => {});
	});
	const cards = $derived(boardCards());
	// Quiet mode: no goal's or agent's ask, and no Claude Code or pi session (kept, and back in Assistant mode).
	const needs = $derived(assistant() ? cards.filter((c) => c.needs && inRepo(filter, c.repo)) : []);
	// A proposal for a new issue, or a write to itsaplan an agent asks for, has no goal (and so no card): it waits in
	// its session.
	// Under a repository, it follows its session's repository; with no session, it shows under All only.
	const proposalRepo = (sessionId: string) => sessions.list.find((t) => t.id === sessionId)?.repo ?? '';
	const issueProposals = $derived(
		assistant() ? proposals.list.filter((p) => !p.goalId && inRepo(filter, proposalRepo(p.sessionId))) : []
	);
	const live = $derived(sessions.list.filter((s) => s.running && (assistant() || s.kind === 'shell') && inRepo(filter, s.repo)));
	const cardLink = (c: (typeof cards)[number]) => cardHref({ goal: resolve('/local/goal'), issue: resolve('/local/issue'), itsaplan: resolve('/itsaplan/issue') }, c);
	// Starred repositories (Local's star), each with a menu of its branches: a branch opens its local changes.
	const stars = $derived(repos.filter((r) => starred.paths.includes(r.path) && inRepo(filter, r.path)));
	let anchors = $state<Record<string, HTMLElement>>({});
	let picking = $state('');
	let pickerOpen = $state(false);
	const branches = $derived(
		[...(stars.find((r) => r.path === picking)?.worktrees ?? []), ...(stars.find((r) => r.path === picking)?.more ?? [])].map((w) => ({
			label: w.branch || w.label,
			hint: w.summary || (w.main ? 'main checkout' : ''),
			href: review(w.path)
		}))
	);
	function pick(path: string) {
		picking = path;
		pickerOpen = true;
	}
	const review = (path: string) => `${resolve('/local/review')}?${new URLSearchParams({ path })}`;
	const item = 'flex h-8 min-w-0 items-center gap-2 px-3 font-sans text-[12.5px] hover:bg-muted';
	// Each part of the page is a card, as the Issues list's lanes are.
	const card = 'overflow-hidden rounded-lg border border-[var(--ds-line)] bg-card';

	// The server builds every PR lane.
	onMount(() => {
		const abort = new AbortController();
		void watchQueue(abort.signal);
		return () => abort.abort();
	});

	const s = $derived(store.snapshot);
	const o = $derived(s?.overview);
	const row = (r: OverviewRow) => {
		const local = localPrQuery(r.member?.url ?? '');
		return overviewRow(r, local ? `${resolve('/local/pr')}?${local}` : resolve('/pr/[owner]/[repo]/[index]', prParams(r.member?.repo ?? '', r.member?.number ?? 0)));
	};
	type Row = ReturnType<typeof row>;
	// A snoozed or muted row leaves at once, before the server's next snapshot says so; a row of another repository
	// than the chosen one doesn't show.
	const keep = (r: OverviewRow) =>
		!hidden(r.member?.url ?? '') && prRowInRepo(filter, forge, r.member?.repo ?? '', r.member?.url ?? '');
	const lane = (l: OverviewLane): LaneData<Row> => ({
		id: l.id,
		label: l.label,
		short: l.countLabel,
		empty: l.empty,
		summary: l.summary || undefined,
		rows: l.rows.filter(keep).map(row),
		parked: l.parked.filter(keep).map(row)
	});
	const lanes = $derived((o?.lanes ?? []).map(lane));
	const action = $derived(lanes.filter((l) => l.id !== 'waiting'));
	const waiting = $derived(lanes.find((l) => l.id === 'waiting'));
	// Open by default, so the reader's own PRs show (the donor starts it collapsed); a collapse is kept in the browser.
	const WAITING_KEY = 'anvil-overview-waiting';
	let waitingOpen = $state(localStorage.getItem(WAITING_KEY) !== 'closed');
	const setWaiting = (open: boolean) => {
		waitingOpen = open;
		localStorage.setItem(WAITING_KEY, open ? 'open' : 'closed');
	};
	let error = $state('');

	async function run(call: () => Promise<unknown>) {
		try {
			await call();
			error = '';
		} catch (e) {
			error = ConnectError.from(e).rawMessage;
		}
	}

	// A lane's count: the queue, filtered to this lane's PRs.
	async function showLane(id: string) {
		const f = s?.filters;
		if (!f) return;
		await run(() => queue.editViewFilters({ filters: { ...f, lane: id } }));
		await goto(resolve('/queue'));
	}

	function jump(id: string) {
		if (id === 'waiting') setWaiting(true);
		document.getElementById(`lane-${id}`)?.scrollIntoView({ block: 'start' });
	}
</script>

<svelte:head><title>Overview · Anvil</title></svelte:head>

<div class="grid h-full min-h-0 grid-rows-[auto_auto_minmax(0,1fr)]">
	<Toolbar title="Overview">
		<div class="w-56">
			<SelectField
				ariaLabel="Repository"
				compact
				value={filter}
				options={repoOptions}
				onchange={(v: string) => setRepo(v)}
			/>
		</div>
		<SyncLine snapshot={s} quiet={forgejo.setUp === false} onrefresh={() => run(() => queue.refresh({}))} />
	</Toolbar>
	<div>
		{#if store.streamError}<Banner tone="danger" icon="alert">Updates stopped: {store.streamError}. Retrying…</Banner>{/if}
		{#if error}<Banner tone="danger" icon="alert">{error}</Banner>{/if}
		{#each failures() as p (p.id)}<Banner tone="danger" icon="alert">{p.error}</Banner>{/each}
		{#if board.error}<Banner tone="danger" icon="alert">{board.error}</Banner>{/if}
	</div>

	<!-- Block layout, not flex or grid: in a fixed-height scroller those squeeze each overflow-hidden section to fit. -->
	<div class="min-h-0 space-y-3 overflow-y-auto p-4">
	<!-- A fixed height: a briefing that arrives, or a long one, never moves the page below; it scrolls inside. -->
	{#if assistant()}
		<section class="{card} h-[220px] overflow-y-auto" aria-label="Briefing box" data-section="briefing" data-testid="briefing-box">
			{#if s?.daily}<DailyBriefing daily={s.daily} canRun={s.rows.length > 0} running={!!s.briefings?.running} runError={s.briefings?.error ?? ''} />
			{:else}<p class="px-3 py-4 font-sans text-[12px] text-muted-foreground">No briefing yet.</p>{/if}
		</section>
	{/if}

	<section aria-label="Lane counts" data-section="lanes">
		{#if o && s?.sync?.checkedAt}
			<nav aria-label="Lanes" class="flex flex-wrap items-center gap-0.5 font-sans text-[12px]">
				{#each lanes as l (l.id)}
					<button
						type="button"
						class="flex gap-1.5 rounded-[var(--ds-radius)] px-1.5 py-0.5 hover:bg-muted {l.rows.length ? 'text-foreground' : 'text-muted-foreground'}"
						aria-label="{l.label}: {l.rows.length}. Go to the lane."
						onclick={() => jump(l.id)}><span>{l.short}</span><span class="font-mono font-semibold">{l.rows.length}</span></button
					>
				{/each}
			</nav>
		{:else}
			<p class="m-0 font-sans text-[12px] text-muted-foreground">The PR lanes count after the first sync.</p>
		{/if}
	</section>

	<section aria-label="Tiles" data-section="tiles"><Tiles tiles={d?.tiles} repositories={d?.repositories ?? []} /></section>

	<section aria-label="Active work" data-section="active">
		<ActiveWork now={d?.now ?? []} next={d?.next ?? []} priorities={d?.priorities ?? []} {nowMs} />
	</section>

	<!-- Three cards: what waits on the reader, the sessions, the starred repositories. -->
	<div class="@container" data-section="today">
	<div class="grid grid-cols-1 gap-3 @3xl:grid-cols-3" data-testid="snapshot">
		<section class={card} aria-label="Needs you">
			<PaneTitle title="Needs you" count={needs.length + issueProposals.length} />
			<ul class="m-0 max-h-[220px] list-none overflow-y-auto p-0">
				{#each issueProposals as p (p.sessionId)}
					<li><button type="button" class="{item} w-full text-left" onclick={() => showInDock(p.sessionId)}><span class="min-w-0 flex-1 truncate">{p.title}</span><span class="flex-none text-primary">{p.kind === 'itsaplan' ? 'write to itsaplan' : 'issue proposal'}</span></button></li>
				{/each}
				{#each needs as c (c.key)}
					<!-- eslint-disable-next-line svelte/no-navigation-without-resolve -- cardLink() resolves the route; only the query differs -->
					<li><a class={item} href={cardLink(c)}><span class="min-w-0 flex-1 truncate">{c.title}</span><span class="flex-none text-primary">{c.needs.replace('Waiting on you: ', '')}</span></a></li>
				{:else}
					{#if !issueProposals.length}<li class="px-3 py-2 font-sans text-[12px] text-muted-foreground">{board.loaded ? 'Nothing waits on you.' : 'Loading…'}</li>{/if}
				{/each}
			</ul>
		</section>
		<section class={card} aria-label="Sessions running" id="sessions-running">
			<PaneTitle title="Sessions running" count={live.length} />
			<ul class="m-0 max-h-[220px] list-none overflow-y-auto p-0">
				{#each live as t (t.id)}
					<li><button type="button" class="{item} w-full text-left" onclick={() => showInDock(t.id)}><i class="block size-[7px] flex-none rounded-full bg-[var(--ds-success)]"></i><span class="min-w-0 flex-1 truncate">{sessionName(t)}</span>{#if t.title}<span class="flex-none text-muted-foreground">{sessionPlace(t)}</span>{/if}</button></li>
				{:else}
					<li class="px-3 py-2 font-sans text-[12px] text-muted-foreground">No session is running.</li>
				{/each}
			</ul>
		</section>
		<section class={card} aria-label="Starred repositories">
			<PaneTitle title="Starred repositories" count={stars.length} />
			<ul class="m-0 max-h-[220px] list-none overflow-y-auto p-0">
				{#each stars as r (r.path)}
					{@const n = r.worktrees.length + r.more.length}
					<li>
						<button type="button" bind:this={anchors[r.path]} class="{item} w-full text-left" aria-haspopup="menu" title={r.path} onclick={() => pick(r.path)}>
							<span class="text-[var(--ds-warning)]"><Icon name="star" size={12} /></span>
							<span class="flex-none font-medium text-foreground">{r.name || folderName(r.path)}</span>
							<span class="ml-auto flex flex-none items-center gap-1 text-muted-foreground">{n} {n === 1 ? 'branch' : 'branches'}<Icon name="chevron-down" size={12} /></span>
						</button>
					</li>
				{:else}
					<li class="px-3 py-2 font-sans text-[12px] text-muted-foreground">Star a repository on <a class="underline" href={resolve('/local')}>Local</a> to see it here.</li>
				{/each}
			</ul>
			<Menu bind:open={pickerOpen} anchor={anchors[picking]} align="start" matchWidth items={branches} />
		</section>
	</div>
	</div>

	<section aria-label="Charts" data-section="charts"><Charts stats={d} /></section>

	<section aria-label="Recent" data-section="recent">
		<RecentActivity issues={d?.recentIssues ?? []} activity={d?.activity ?? []} {nowMs} />
	</section>

	<section class={card} aria-label="Pull requests" data-section="prs">
	<PaneTitle title="Pull requests" />

	{#if forgejo.setUp === false}
		<AdapterHint text="Your pull requests on a Forgejo server show here with the Forgejo adapter." section="forgejo" />
	{:else if s && !s.login}
		<p class="px-3 py-4 text-muted-foreground"><a class="underline" href="{resolve('/')}?section=forgejo">Sign in to Forgejo</a> to see your PRs.</p>
	{:else if o && s?.sync?.checkedAt}
		<OverviewLanes
			lanes={action}
			{waiting}
			{waitingOpen}
			onToggleWaiting={() => setWaiting(!waitingOpen)}
			onQueue={showLane}
			allClear={action.every((l) => l.rows.length === 0)}
			summary={action.every((l) => l.rows.length === 0) ? undefined : o.briefing || undefined}
			footnote={o.unchecked > 0 ? `Status not checked yet for ${o.unchecked} of your PRs. They join a lane when Forgejo reports it.` : undefined}
		>
			{#snippet actions(r: Row)}
				{#if r.source.canMerge && r.source.member}<QuickMerge member={r.source.member} />{/if}
				<!-- A base-branch row (its own title) is about the branch, not the merged PR: nothing to snooze. -->
				{#if !r.source.title && r.source.member}<SnoozeMenu member={r.source.member} login={s?.login ?? ''} />{/if}
			{/snippet}
		</OverviewLanes>
	{:else if s}
		<!-- Before the first sync the lanes are empty, which is not the same as all clear. -->
		<p class="px-3 py-4 text-muted-foreground">{s.sync?.message || 'Loading…'}</p>
	{/if}
	</section>
	</div>
</div>
