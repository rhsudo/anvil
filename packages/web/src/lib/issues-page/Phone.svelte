<!--
	The Issues page on a phone: a list with its tabs, or the board with one column a screen, swiped sideways. Search is in the
	top bar; list or board, the grouping, the types and folding are in one sheet, and what is done with a lane in another
	(PhoneLanes.svelte). A finished milestone and the completed ones have no column: the board shows them under each. Its behaviour is state.svelte.ts's.
-->
<script lang="ts" module>
	/** What the reader opened with Show more, until the page is loaded again: Back returns to the same place, not to a shorter list. */
	let shownMore: Record<string, number> = {};
</script>

<script lang="ts">
	import { onDestroy } from 'svelte';
	import { resolve } from '$app/paths';
	import { page } from '$app/state';
	import { EmptyState, Icon, PhonePager, PhoneRow, PhoneSelect, PhoneSheet, PhoneSwitch, phone, type PhonePageData, press } from '@anvil/design-system';
	import { dayOf, dueDate, laneLine, overdue, type Lane, type ReadyGroup } from '#lib/board.ts';
	import { compact, short } from '#lib/duration.ts';
	import { assistant } from '#lib/mode.svelte.ts';
	import { localPr, prHref, prLabel } from '#lib/prLinks.ts';
	import TopBar from '#lib/shell/TopBar.svelte';
	import { folderName } from '#lib/terminals.svelte.ts';
	import Title from '#lib/Title.svelte';
	import PhoneLanes from './PhoneLanes.svelte';
	import { COLUMNS, FIRST, GROUPINGS, MILESTONES, READY, TYPES, finished, type Card, type IssuesPage } from './state.svelte.ts';

	let { issues }: { issues: IssuesPage } = $props();

	// Where the reader was: the tab, the column, and how far down each was scrolled. Kept in the browser, as the folds are.
	const PLACE = 'anvil.issues.phone';
	type Place = { tab: string; column: string; tops: Record<string, number> };
	const kept = ((): Partial<Place> => {
		try {
			return (JSON.parse(localStorage.getItem(PLACE) ?? '{}') ?? {}) as Partial<Place>;
		} catch {
			return {};
		}
	})();
	let column = $state(kept.column ?? COLUMNS[0].lane);
	const tops: Record<string, number> = { ...kept.tops };
	// svelte-ignore state_referenced_locally
	if (page.url.hash) {
		// A link to a repository or a milestone: the list draws each once, and every open one.
		issues.view = 'list';
		issues.tab = 'open';
		tops['list open'] = 0;
	} else if (kept.tab && issues.tab === 'open') issues.tab = kept.tab;
	function keep() {
		try {
			localStorage.setItem(PLACE, JSON.stringify({ tab: issues.tab, column, tops } satisfies Place));
		} catch {
			// Storage full or off: the place lasts this visit only.
		}
	}
	// Written as the tab or the column changes and as the page is left or hidden: never on a scroll, which is many events a second.
	$effect(keep);
	onDestroy(keep);
	// svelte-ignore state_referenced_locally
	issues.limits = { ...shownMore, ...issues.limits };
	$effect(() => {
		shownMore = { ...issues.limits };
	});
	const scrolled = (id: string, top: number) => {
		tops[id] = top;
	};
	const opensAt = (id: string) => (el: HTMLElement) => {
		el.scrollTop = tops[id] ?? 0;
	};
	/** Only the bar of tabs scrolls: scrollIntoView would move the page too. */
	const showsCurrent = (nav: HTMLElement) => {
		const tab = issues.tabItems.findIndex((t) => t.id === issues.tab);
		const el = nav.children[tab] as HTMLElement | undefined;
		if (el) nav.scrollLeft = el.offsetLeft + el.offsetWidth / 2 - nav.clientWidth / 2;
	};

	let searchOpen = $state(false);
	const searchShows = $derived(searchOpen || !!issues.query);
	let viewOpen = $state(false);
	/** The repository, or its lane, whose menu is open. */
	let menu = $state<{ repo: string; id?: bigint }>();
	const pages: PhonePageData[] = $derived(COLUMNS.map((c) => ({ id: c.lane, label: c.title, count: issues.inLane(c.lane).length })));

	function toggleSearch() {
		if (searchShows) issues.query = '';
		searchOpen = !searchShows;
	}

	/** One line of a card: the desktop's words, with its state, its priority and its last change. */
	const about = (c: Card) =>
		[
			c.place,
			c.issue?.state.replaceAll('_', ' '),
			c.priority,
			c.goal && ['goal', c.goal.progress !== 'ready' && c.goal.progress.replaceAll('_', ' '), c.groups.length && `${c.groups.filter((g) => g.state === 'done').length}/${c.groups.length} groups`].filter(Boolean).join(' · '),
			c.issue?.automated && 'automated',
			c.issue?.ready && 'ready',
			c.corrections && `${c.corrections} ${c.corrections === 1 ? 'correction' : 'corrections'}`,
			c.live && 'session',
			compact(c.goal?.stats ?? c.issue?.stats, issues.now) || (issues.now && short(issues.now - c.updated))
		]
			.filter(Boolean)
			.join(' · ');
	const TYPE_TAGS: Record<string, Parameters<typeof phone.tag>[0]> = { bug: 'danger', work: 'info', idea: 'warn' };

	/** Over the card's own link, which covers the whole card. */
	const inner = 'relative z-[1] inline-flex min-h-11 min-w-11 items-center text-[13px] text-muted-foreground underline [overflow-wrap:anywhere]';
	const alert = 'px-4 py-2 font-sans text-[14px] text-[var(--ds-danger)] [overflow-wrap:anywhere]';
	const quiet = 'px-4 py-3 font-sans text-[14px] text-muted-foreground';
	const fold = 'flex min-h-11 min-w-0 flex-1 touch-manipulation items-center gap-2 py-1.5 pl-4 text-left font-sans';
</script>

{#snippet card(c: Card, group?: ReadyGroup)}
	<li class="{phone.card(!!c.needs)} relative [overflow-wrap:anywhere] active:bg-muted" data-testid="board-card">
		<!-- eslint-disable-next-line svelte/no-navigation-without-resolve -- href() resolves the route; only the query differs -->
		<a class="flex min-h-11 items-center font-[550] leading-[1.35] after:absolute after:inset-0 after:content-['']" href={issues.href(c)}>{c.title}</a>
		<p class="mt-1 flex flex-wrap items-center gap-x-2 gap-y-1 text-[13px] leading-[1.5] text-muted-foreground">
			{#if c.issue?.key}<span class="font-mono" data-testid="issue-key">{c.issue.key}</span>{/if}
			{#if c.issue?.type}<span class={phone.tag(TYPE_TAGS[c.issue.type])} data-testid="issue-type">{c.issue.type}</span>{/if}
			<span data-testid="card-about">{about(c)}</span>
		</p>
		{#if c.phase}
			<p class="text-[14px] {c.needs ? 'font-[550] text-[var(--ds-warning)]' : 'text-muted-foreground'}" data-testid="card-phase">
				<!-- eslint-disable-next-line svelte/no-navigation-without-resolve -- phasePr resolves the route -->
				{#if c.phase.prUrl}<a class="{inner} text-inherit" href={issues.phasePr(c.phase.prUrl)}>{c.phase.line}</a>{:else}{c.phase.line}{/if}
			</p>
		{/if}
		<!-- Quiet mode: no goal group's PR. -->
		{#each assistant() ? c.groups.filter((g) => g.prUrl && g.state !== 'done') : [] as g (g.n)}
			<!-- eslint-disable-next-line svelte/no-navigation-without-resolve -- a Local PR's page, or Forgejo's outside Anvil -->
			<div><a class={inner} href={prHref(g.prUrl, resolve('/local/pr'))} {...localPr(g.prUrl) ? {} : { target: '_blank', rel: 'noreferrer' }}>{prLabel(g.prUrl)} · group {g.n}: {g.title}</a></div>
		{/each}
		{#if c.issue?.forgejoUrl}
			<!-- eslint-disable-next-line svelte/no-navigation-without-resolve -- Forgejo's page, outside Anvil -->
			<div><a class={inner} href={c.issue.forgejoUrl} target="_blank" rel="noreferrer">On Forgejo ↗</a></div>
		{/if}
		{#if group === 'queue'}
			<!-- Only a ready issue queues: an approved goal whose issue isn't marked yet asks for the mark first. -->
			<button type="button" class="{phone.btn('primary', true)} relative z-[1] mt-2 w-full" disabled={issues.busy} onclick={press(() => (c.issue?.ready ? issues.queue(c) : issues.markReady(c)))}
				>{!c.issue?.ready ? 'Mark ready for work' : c.goal?.progress === 'ready' ? 'Queue' : 'Queue as one-shot'}</button
			>
		{:else if group === 'goal' && c.goal?.progress === 'setup'}
			<p class="mt-1 text-[13px] text-muted-foreground">Being set up</p>
		{:else if group === 'goal'}
			<a class="{phone.btn('default', true)} relative z-[1] mt-2" href="{resolve('/local/issue')}?id={encodeURIComponent(c.issue?.id ?? '')}">Set up its goal</a>
		{:else if group === 'queued'}
			{@const q = issues.queued(c)}
			<p class="text-[13px] text-muted-foreground"><a class={inner} href={resolve('/work')}>{q.place}</a> · <span data-testid="queued-agent">{q.agent}</span></p>
		{/if}
	</li>
{/snippet}

{#snippet cards(list: Card[], key: string, label: string)}
	<!-- Three at first; then three more, or all. -->
	{@const first = issues.limitOf(key)}
	{#if list.length}
		<ul class="flex flex-col gap-2.5 px-4 pt-1 pb-3" aria-label={label}>
			{#each list.slice(0, first) as c (c.key)}{@render card(c)}{/each}
		</ul>
	{/if}
	{#if list.length > first}
		<div class="flex gap-2.5 px-4 pb-3">
			<button type="button" class={phone.btn('default', true)} onclick={() => issues.showMore(key)}>Show {Math.min(FIRST, list.length - first)} more</button>
			<button type="button" class={phone.btn('default', true)} onclick={() => issues.showAll(key)}>Show all ({list.length})</button>
		</div>
	{/if}
{/snippet}

{#snippet lane(repo: string, name: string, list: Card[], label: string, scope: string)}
	{@const key = issues.key(repo, name)}
	{@const l = issues.laneNamed(repo, name)}
	{@const open = issues.isOpen(key)}
	{@const older = issues.view === 'list' && issues.tab === 'done' && !issues.query.trim() ? issues.olderDone(repo, name) : 0}
	{@const late = !!l?.due && l.done < l.total && overdue(l.due)}
	<section class="border-b border-border" data-testid="initiative" aria-label={name} id={l && issues.byMilestone && issues.view === 'list' ? `milestone-${l.id}` : undefined}>
		<div class="flex items-center pr-1.5" data-testid="lane-row">
			<button type="button" class={fold} aria-expanded={open} aria-label="{name}, {issues.openIn(repo, name)} open" onclick={() => issues.flip(key)}>
				<Icon name={open ? 'chevron-down' : 'chevron-right'} size={16} class="flex-none text-muted-foreground" />
				<span class="min-w-0 flex-1">
					<span class="block text-[15px] font-[550] leading-[1.35] [overflow-wrap:anywhere]" data-testid="lane-name">{name}</span>
					{#if l && laneLine(l.goal)}<span class="block truncate text-[13px] text-muted-foreground" data-testid="lane-goal">{laneLine(l.goal)}</span>{/if}
					<span class="block text-[13px] text-muted-foreground">
						{issues.openIn(repo, name)} open{#if l}&nbsp;· <span data-testid="lane-progress">{l.done} of {l.total}</span>{#if l.due}&nbsp;· <span class={late ? 'text-[var(--ds-danger)]' : ''} data-testid="milestone-due">{late ? 'overdue, ' : ''}due {dueDate(l.due)}</span>{/if}{#if l.ageMs !== undefined}&nbsp;· {short(Number(l.ageMs))} old{/if}{#if l.leadMs}&nbsp;· lead {short(Number(l.leadMs))}{/if}{/if}
					</span>
				</span>
			</button>
			{#if l}<button type="button" class={phone.iconBtn} aria-haspopup="dialog" aria-label="{issues.noun} actions: {name}" onclick={() => (menu = { repo, id: l.id })}><Icon name="more" size={22} /></button>{/if}
		</div>
		{#if l && issues.byMilestone && finished(l)}
			<div class="px-4 pb-3"><button type="button" class={phone.btn('default', true)} aria-label="Mark complete: {name}" disabled={issues.busy} onclick={press(() => issues.complete(l))}>Mark complete</button></div>
		{/if}
		{#if open}
			{@render cards(list, `${key}\n${scope}`, `${label} · ${folderName(repo)} · ${name}`)}
			{#if older}<div class="px-4 pb-3"><button type="button" class={phone.btn('default', true)} onclick={() => (issues.allDone = !issues.allDone)}>{issues.allDone ? 'Last 14 days' : `Show all (${older} older)`}</button></div>{/if}
		{/if}
	</section>
{/snippet}

{#snippet repositories(at?: Lane)}
	<!-- Each repository's lanes; in a column of the board, only those with something there. -->
	{#each issues.repos as repo (repo)}
		{@const names = issues.initiativesOf(repo).filter((name) => !at || issues.inLane(at, repo, name).length || issues.finishedIn(repo, name).length)}
		{#if names.length || !at}
			{@const open = issues.byMilestone || issues.isOpen(repo)}
			<section data-testid="swimlane" aria-label={folderName(repo)} id={at ? undefined : repo}>
				{#if !issues.byMilestone}
					<div class="flex items-center border-b border-border bg-sidebar pr-1.5">
						<button type="button" class={fold} aria-expanded={open} onclick={() => issues.flip(repo)}>
							<Icon name={open ? 'chevron-down' : 'chevron-right'} size={16} class="flex-none text-muted-foreground" />
							<span class="min-w-0 truncate text-[13px] font-[650]">{folderName(repo)}</span>
							{#if issues.orchestrating(repo)}<span class="flex-none text-[13px] text-muted-foreground" data-testid="orchestrating">Orchestrating</span>{/if}
						</button>
						<button type="button" class={phone.iconBtn} aria-haspopup="dialog" aria-label="Repository actions: {folderName(repo)}" onclick={() => (menu = { repo })}><Icon name="more" size={22} /></button>
					</div>
				{/if}
				{#if open}
					{#each names as name (name)}
						{@const done = issues.finishedIn(repo, name)}
						{#if at && done.length}
							{@render lane(repo, name, done, 'Done', 'done')}
						{:else if at}
							{@render lane(repo, name, issues.inLane(at, repo, name), COLUMNS.find((c) => c.lane === at)?.title ?? '', at)}
						{:else}
							{@render lane(repo, name, issues.inTab(repo, name), issues.tabOf.label, issues.tab)}
						{/if}
					{/each}
					{#if !at && issues.archivedIssues(repo).length}
						{@const gone = issues.archivedIssues(repo)}
						<details open={!!issues.query.trim()} class="border-b border-border" data-testid="archived-issues">
							<summary class="{phone.heading} min-h-11 touch-manipulation px-4 py-3">Archived issues {gone.length}</summary>
							{#each gone as i (i.id)}<PhoneRow one title={i.title} sub={i.key || undefined} href={issues.issueHref(i.id)} />{/each}
						</details>
					{/if}
				{/if}
			</section>
		{/if}
	{/each}
	{#if issues.completed.length}{@render completedMilestones(!at)}{/if}
{/snippet}

{#snippet completedMilestones(linked: boolean)}
	<!-- `linked`: the list draws each once, so a link finds it there. -->
	{@const open = issues.completedOpen()}
	<section data-testid="completed-milestones" aria-label="Completed">
		<div class="flex border-b border-border bg-sidebar">
			<button type="button" class={fold} aria-expanded={open} onclick={() => issues.flipCompleted()}>
				<Icon name={open ? 'chevron-down' : 'chevron-right'} size={16} class="flex-none text-muted-foreground" />
				<span class="text-[13px] font-[650]">Completed {issues.completed.length}</span>
			</button>
		</div>
		{#if open}
			{#each issues.completed as m (m.id)}
				{@const all = issues.completedIn(m)}
				<section class="border-b border-border" data-testid="completed-milestone" aria-label={m.name} id={linked ? `milestone-${m.id}` : undefined}>
					<div class="flex items-center gap-2 pr-4">
						<button type="button" class={fold} aria-expanded={issues.completedOpen(m)} onclick={() => issues.flipCompleted(m)}>
							<Icon name={issues.completedOpen(m) ? 'chevron-down' : 'chevron-right'} size={16} class="flex-none text-muted-foreground" />
							<span class="min-w-0 flex-1">
								<span class="block text-[15px] font-[550] leading-[1.35] [overflow-wrap:anywhere]" data-testid="completed-name">{m.name}</span>
								<span class="block text-[13px] text-muted-foreground"><span data-testid="completed-on">completed {dayOf(Number(m.completedMs))}</span> · {m.done} of {m.total}</span>
							</span>
						</button>
						<button type="button" class={phone.btn('default', true)} aria-label="Reopen: {m.name}" disabled={issues.busy} onclick={press(() => issues.reopen(m))}>Reopen</button>
					</div>
					{#if issues.completedOpen(m)}
						{@render cards(all, `completed\n${m.id}`, `Completed · ${m.name}`)}
						{#if !all.length}<p class={quiet}>No issue to show.</p>{/if}
					{/if}
				</section>
			{/each}
		{/if}
	</section>
{/snippet}

<svelte:window onpagehide={keep} />
<svelte:document onvisibilitychange={keep} />
<Title page="Issues" />
<TopBar>
	<button type="button" class={phone.iconBtn} aria-label="Search" aria-expanded={searchShows} onclick={toggleSearch}><Icon name={searchShows ? 'close' : 'search'} size={22} /></button>
	<button type="button" class={phone.iconBtn} aria-label="View and filters" aria-haspopup="dialog" onclick={() => (viewOpen = true)}><Icon name="filter" size={22} /></button>
</TopBar>

<div class="flex h-full min-h-0 flex-col">
	{#if searchShows}
		<div class="flex-none border-b border-border bg-sidebar px-4 py-2">
			<label class={phone.search}>
				<Icon name="search" size={18} />
				<input
					type="search"
					class={phone.searchInput}
					aria-label="Search issues"
					placeholder="Title, key, lane…"
					bind:value={issues.query}
					{@attach (el: HTMLElement) => {
						if (searchOpen) el.focus();
					}}
				/>
			</label>
		</div>
	{/if}
	{#if issues.types.length}
		<div class="flex-none border-b border-border px-4 py-1.5">
			<button type="button" class="{phone.btn('default', true)} max-w-full" aria-label="Show every type, not only {issues.pickedNames}" onclick={() => issues.setTypes([])}><span class="truncate">Only {issues.pickedNames}</span><Icon name="close" size={16} /></button>
		</div>
	{/if}
	{#if issues.error && !menu && !issues.editing}<p role="alert" class="{alert} flex-none">{issues.error}</p>{/if}
	{#if issues.view === 'board' && issues.query.trim() && issues.doneCount}
		<!-- Done has no column: a search says what it found there, and goes to it. -->
		<div class="flex-none px-4 py-1.5"><button type="button" class={phone.btn('default', true)} onclick={() => issues.showIn('done')}>{issues.doneCount} more in Done</button></div>
	{/if}

	{#if issues.view === 'list'}
		<nav class={phone.pagerNames} aria-label="Issue states" {@attach showsCurrent}>
			{#each issues.tabItems as t (t.id)}
				<button type="button" class={phone.section} aria-current={t.id === issues.tab ? 'page' : undefined} onclick={() => (issues.tab = t.id)}>{t.label} {#if issues.settled}<small class={phone.sectionCount}>{t.count}</small>{/if}</button>
			{/each}
		</nav>
	{/if}

	{#if !issues.settled}
		<p class={quiet} role="status">Loading…</p>
	{:else if issues.view === 'board' && !issues.empty}
		<div class="min-h-0 flex-1">
			<PhonePager label="Columns" {pages} bind:current={column} {tops} onscrolled={scrolled}>
				{#snippet children(p: PhonePageData)}
					{@const at = p.id as Lane}
					{#if !p.count}<p class={quiet}>Nothing in {p.label}.</p>{/if}
					{@render repositories(at)}
				{/snippet}
			</PhonePager>
		</div>
	{:else}
		<!-- Each tab is a list of its own, with its own place. -->
		{#each [`list ${issues.tab}`] as id (id)}
			<div class="min-h-0 flex-1 overflow-y-auto" data-testid="issues-list" {@attach opensAt(id)} onscroll={(event) => scrolled(id, event.currentTarget.scrollTop)}>
				{#if issues.toDo}
					{#if issues.queueError}<p role="alert" class={alert}>{issues.queueError}</p>{/if}
					{#if issues.loaded && issues.queues}
						{#each READY as g (g.id)}
							{@const list = issues.readyIn(g.id)}
							<section aria-label={g.title}>
								<div class={phone.caption}>
									<h2 class={phone.heading}>{g.title}</h2>
									<span class={phone.heading}>{list.length}</span>
								</div>
								{#if list.length}
									<ul class="flex flex-col gap-2.5 px-4 pb-2">{#each list as c (c.key)}{@render card(c, g.id)}{/each}</ul>
								{:else}
									<p class={quiet}>{g.none}</p>
								{/if}
							</section>
						{/each}
					{/if}
				{:else if issues.empty}
					<EmptyState title={issues.empty.title} text={issues.empty.text}>
						{#if issues.types.length || issues.query.trim()}
							<button
								type="button"
								class={phone.btn('primary')}
								onclick={() => {
									issues.setTypes([]);
									issues.query = '';
								}}>Clear filter</button
							>
						{/if}
					</EmptyState>
				{:else}
					{@render repositories()}
				{/if}
			</div>
		{/each}
	{/if}
</div>

<PhoneSheet title="View and filters" flush bind:open={viewOpen}>
	<div class={phone.fields}>
		<PhoneSelect label="Show as" value={issues.view} options={[{ value: 'list', label: 'List' }, { value: 'board', label: 'Board' }]} onchange={(v: string) => issues.setView(v)} />
		<PhoneSelect label="Group by" value={issues.by} options={GROUPINGS.map((g) => ({ value: g.id, label: g.label }))} onchange={(v: string) => issues.setBy(v)} />
	</div>
	<h3 class="{phone.heading} px-4 pt-5 pb-2">Only these types</h3>
	<div class={phone.fields} role="group" aria-label="Type">
		{#each TYPES as t (t.id)}<PhoneSwitch label={t.label} checked={issues.types.includes(t.id)} onchange={() => issues.toggleType(t.id)} />{/each}
	</div>
	<div class="{phone.btns} px-4 pt-4">
		<button type="button" class={phone.btn()} onclick={() => issues.foldAll(true)}>Fold all</button>
		<button type="button" class={phone.btn()} onclick={() => issues.foldAll(false)}>Unfold all</button>
	</div>
	{#if issues.byMilestone}
		<div class="px-4 pt-2.5">
			<button
				type="button"
				class="{phone.btn()} w-full"
				onclick={() => {
					viewOpen = false;
					issues.edit({ repo: MILESTONES, what: 'new', value: '' });
				}}>New milestone</button
			>
		</div>
	{/if}
	<div class="px-4 pt-2.5"><button type="button" class="{phone.btn('primary')} w-full" onclick={() => (viewOpen = false)}>Done</button></div>
</PhoneSheet>

<PhoneLanes {issues} bind:menu />
