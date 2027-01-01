<!--
	The Overview on a computer: a dashboard of everything worth seeing in Anvil, each item one click from its place. Top to
	bottom: the Briefing, the PR lane counts, the tiles, the milestones, Active work, what waits on the reader with the
	sessions and starred repositories, the charts, recent issues beside the activity feed, then the pull request lanes.
	Its behaviour is state.svelte.ts's.
-->
<script lang="ts">
	import { resolve } from '$app/paths';
	import { Banner, Icon, Menu, OverviewLanes, PaneTitle, SelectField, Toolbar } from '@anvil/design-system';
	import AdapterHint from '#lib/AdapterHint.svelte';
	import { assistant } from '#lib/mode.svelte.ts';
	import ActiveWork from '#lib/overview/ActiveWork.svelte';
	import Charts from '#lib/overview/Charts.svelte';
	import Milestones from '#lib/overview/Milestones.svelte';
	import RecentActivity from '#lib/overview/RecentActivity.svelte';
	import Tiles from '#lib/overview/Tiles.svelte';
	import QuickMerge from '#lib/QuickMerge.svelte';
	import SnoozeMenu from '#lib/SnoozeMenu.svelte';
	import SyncLine from '#lib/SyncLine.svelte';
	import { folderName, sessionName, sessionPlace, showInDock } from '#lib/terminals.svelte.ts';
	import Title from '#lib/Title.svelte';
	import DesktopBriefing from './DesktopBriefing.svelte';
	import type { OverviewPage, Row } from './state.svelte.ts';
	import { counts } from './words.ts';

	let { page }: { page: OverviewPage } = $props();
	const d = $derived(page.d);

	// A starred repository's menu of its branches.
	let anchors = $state<Record<string, HTMLElement>>({});
	let picking = $state('');
	let pickerOpen = $state(false);
	function pick(path: string) {
		picking = path;
		pickerOpen = true;
	}
	const item = 'flex h-8 min-w-0 items-center gap-2 px-3 font-sans text-[12.5px] hover:bg-muted';
	// Each part of the page is a card, as the Issues list's lanes are.
	const card = 'overflow-hidden rounded-lg border border-[var(--ds-line)] bg-card';

	function jump(id: string) {
		if (id === 'waiting') page.setWaiting(true);
		document.getElementById(`lane-${id}`)?.scrollIntoView({ block: 'start' });
	}
</script>

<Title page="Overview" />

<div class="grid h-full min-h-0 grid-rows-[auto_auto_minmax(0,1fr)]">
	<Toolbar title="Overview">
		<div class="w-56">
			<SelectField
				ariaLabel="Repository"
				compact
				value={page.filter}
				options={page.repoOptions}
				onchange={(v: string) => page.setRepo(v)}
			/>
		</div>
		<SyncLine snapshot={page.s} quiet={page.noForge} onrefresh={page.refresh} />
	</Toolbar>
	<div>
		{#each page.errors as e (e.id)}<Banner tone="danger" icon="alert">{e.text}</Banner>{/each}
	</div>

	<!-- Block layout, not flex or grid: in a fixed-height scroller those squeeze each overflow-hidden section to fit. -->
	<div class="min-h-0 space-y-3 overflow-y-auto p-4">
	<!-- The briefing's body has a fixed height: a briefing that arrives, or a long one, never moves the page below. -->
	{#if assistant()}
		<section class={card} aria-label="Briefing box" data-section="briefing" data-testid="briefing-box">
			<DesktopBriefing briefing={page.briefing} />
		</section>
	{/if}

	<section aria-label="Lane counts" data-section="lanes">
		{#if page.synced}
			<nav aria-label="Lanes" class="flex flex-wrap items-center gap-0.5 font-sans text-[12px]">
				{#each page.lanes as l (l.id)}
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

	<section aria-label="Tiles" data-section="tiles"><Tiles tiles={counts(d)} /></section>

	<div class="@container" data-section="milestones"><Milestones milestones={d?.milestones ?? []} unassigned={d?.noMilestone ?? 0} charts={page.charts} /></div>

	<section aria-label="Active work" data-section="active">
		<ActiveWork now={d?.now ?? []} next={d?.next ?? []} priorities={d?.priorities ?? []} nowMs={page.nowMs} />
	</section>

	<!-- Three cards: what waits on the reader, the sessions, the starred repositories. -->
	<div class="@container" data-section="today">
	<div class="grid grid-cols-1 gap-3 @3xl:grid-cols-3" data-testid="snapshot">
		<section class={card} aria-label="Needs you">
			<PaneTitle title="Needs you" count={page.needs.length + page.issueProposals.length} />
			<ul class="m-0 max-h-[220px] list-none overflow-y-auto p-0">
				{#each page.issueProposals as p (p.sessionId)}
					<li><button type="button" class="{item} w-full text-left" onclick={() => showInDock(p.sessionId)}><span class="min-w-0 flex-1 truncate">{p.title}</span><span class="flex-none text-primary">issue proposal</span></button></li>
				{/each}
				{#each page.needs as c (c.key)}
					<!-- eslint-disable-next-line svelte/no-navigation-without-resolve -- cardLink() resolves the route; only the query differs -->
					<li><a class={item} href={page.cardLink(c)}><span class="min-w-0 flex-1 truncate">{c.title}</span><span class="max-w-[60%] flex-none truncate text-primary" title={c.needs}>{c.needs}</span></a></li>
				{:else}
					{#if !page.issueProposals.length}<li class="px-3 py-2 font-sans text-[12px] text-muted-foreground">{page.needsLoaded ? 'Nothing waits on you.' : 'Loading…'}</li>{/if}
				{/each}
			</ul>
		</section>
		<section class={card} aria-label="Sessions running" id="sessions-running">
			<PaneTitle title="Sessions running" count={page.live.length} />
			<ul class="m-0 max-h-[220px] list-none overflow-y-auto p-0">
				{#each page.live as t (t.id)}
					<li><button type="button" class="{item} w-full text-left" onclick={() => showInDock(t.id)}><i class="block size-[7px] flex-none rounded-full bg-[var(--ds-success)]"></i><span class="min-w-0 flex-1 truncate">{sessionName(t)}</span>{#if t.title}<span class="flex-none text-muted-foreground">{sessionPlace(t)}</span>{/if}</button></li>
				{:else}
					<li class="px-3 py-2 font-sans text-[12px] text-muted-foreground">No session is running.</li>
				{/each}
			</ul>
		</section>
		<section class={card} aria-label="Starred repositories">
			<PaneTitle title="Starred repositories" count={page.stars.length} />
			<ul class="m-0 max-h-[220px] list-none overflow-y-auto p-0">
				{#each page.stars as r (r.path)}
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
			<Menu bind:open={pickerOpen} anchor={anchors[picking]} align="start" matchWidth items={page.branches(picking)} />
		</section>
	</div>
	</div>

	<section aria-label="Charts" data-section="charts"><Charts charts={page.charts} /></section>

	<section aria-label="Recent" data-section="recent">
		<RecentActivity issues={d?.recentIssues ?? []} activity={d?.activity ?? []} nowMs={page.nowMs} />
	</section>

	<section class={card} aria-label="Pull requests" data-section="prs">
	<PaneTitle title="Pull requests" />

	{#if page.noForge}
		<AdapterHint text="Your pull requests on a Forgejo server show here with the Forgejo adapter." section="forgejo" />
	{:else if page.s && !page.s.login}
		<p class="px-3 py-4 text-muted-foreground"><a class="underline" href="{resolve('/settings')}?section=forgejo">Sign in to Forgejo</a> to see your PRs.</p>
	{:else if page.synced}
		<OverviewLanes
			lanes={page.action}
			waiting={page.waiting}
			waitingOpen={page.waitingOpen}
			onToggleWaiting={() => page.setWaiting(!page.waitingOpen)}
			onQueue={page.showLane}
			allClear={page.allClear}
			summary={page.summary}
			footnote={page.footnote}
		>
			{#snippet actions(r: Row)}
				{#if r.source.canMerge && r.source.member}<QuickMerge member={r.source.member} />{/if}
				<!-- A base-branch row (its own title) is about the branch, not the merged PR: nothing to snooze. -->
				{#if !r.source.title && r.source.member}<SnoozeMenu member={r.source.member} login={page.s?.login ?? ''} />{/if}
			{/snippet}
		</OverviewLanes>
	{:else if page.s}
		<!-- Before the first sync the lanes are empty, which is not the same as all clear. -->
		<p class="px-3 py-4 text-muted-foreground">{page.s.sync?.message || 'Loading…'}</p>
	{/if}
	</section>
	</div>
</div>
