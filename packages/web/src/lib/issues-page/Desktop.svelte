<!--
	The Issues page on a computer, as a list by lane (tabs: Open, Ready for work, In progress, Done, Parked) or as a board, the reader's
	pick, remembered; each lane (or a lane's column) shows three cards, then three more or all. The board: every open issue on its way from inbox to review (issue → goal → groups → pull requests), placed
	by what Anvil recorded (lib/board.ts), never dragged. A card says where its work is and what waits on the reader; an
	issue filed on Forgejo before Anvil stopped filing links there. Its corrections are a count on it. Done
	issues are only in the list: its Done tab shows the last 14 days, the latest first, unless asked for all or searched,
	and a board search that matches some links there. An open idea is in the first column, parked issues wait behind the
	lane's "n parked", and a lane with nothing in a column is only its row. A card opens its issue, else its goal (a lane's).
	Each repository folds, and in it each lane (Anvil's own, in the reader's order, empty ones too, no lane last); folds are
	remembered. A lane's row shows its goal's first line, done of total, its age and its lead time; its menu renames it,
	edits its goal or archives it, and it moves by drag or Alt+Up/Down. Archived lanes wait in a fold with Restore, and
	archived issues in one of their own, whose links open the issue (Unarchive is on its page); a search opens it. In a
	column, what waits on the reader comes first, then by priority. The search filters every card and opens what it found.
	The type filter (bugs, work, ideas; none picked is all, remembered) narrows it all too, and hides the lanes it empties;
	a correction's own card and a goal without its issue show only with none picked.
	Two tabs across the top, the pick remembered: Initiatives is all of the above; Milestones draws the same cards with the
	milestones as the lanes, in one section for every repository, each card naming its repository and lane. A milestone's
	row shows its due day, and when it is overdue; its menu sets that, and marks it complete instead of archiving. One whose
	issues are all closed opens to them and has Mark complete on its row. The completed ones wait in a folded Completed
	section below, the latest first, each with its day, its issues and Reopen; a search opens what it found there.
	The Ready for work tab is the reader's to-do list, not lanes: what they can queue now (its count), what needs a goal
	first, and what is queued already, in the queue's order. Quiet mode, which hides goals, lists it by lane.
	Its behaviour is state.svelte.ts's.
-->
<script lang="ts">
	import Title from '#lib/Title.svelte';
	import { resolve } from '$app/paths';
	import { Banner, EmptyState, Icon, Menu, press, PRTabs, ProgressBar, SearchField, SegmentedControl, Toolbar, btn, input, paneTitle, pill, textarea, toneText } from '@anvil/design-system';
	import { dayOf, dueDate, laneLine, overdue, type ReadyGroup } from '#lib/board.ts';
	import { folderName } from '#lib/terminals.svelte.ts';
	import { compact, short } from '#lib/duration.ts';
	import { localPr, prHref, prLabel } from '#lib/prLinks.ts';
	import { assistant } from '#lib/mode.svelte.ts';
	import { COLUMNS, FIRST, GROUPINGS, READY, STATE, TYPES, TYPE_TONES, finished, type Card, type Group, type IssuesPage } from './state.svelte.ts';

	let { issues }: { issues: IssuesPage } = $props();

	// The summary's click sets the fold itself (the browser's own toggle is cancelled), so the state is the one source.
	// A link in it still goes; a button in it doesn't fold.
	function flip(e: MouseEvent, fold: () => void) {
		if ((e.target as Element).closest('a')) return;
		e.preventDefault();
		if (!(e.target as Element).closest('button')) fold();
	}
	let menuOpen = $state('');
	let menuAnchors = $state<Record<string, HTMLElement>>({});
	const laneItems = (repo: string, l: Group) => [
		{ label: 'Rename', onselect: () => issues.edit({ repo, id: l.id, what: 'name', value: l.name }) },
		{ label: 'Goal', onselect: () => issues.edit({ repo, id: l.id, what: 'goal', value: l.goal }) },
		...(issues.byMilestone
			? [
					{ label: 'Due date', onselect: () => issues.edit({ repo, id: l.id, what: 'due', value: l.due ?? '' }) },
					...(l.due ? [{ label: 'Clear due date', onselect: () => issues.clearDue(l) }] : []),
					{ separator: true },
					{ label: 'Mark complete', hint: l.done < l.total ? `${l.total - l.done} open` : '', onselect: () => issues.complete(l) }
				]
			: [{ separator: true }, { label: 'Archive', hint: l.done < l.total ? `${l.total - l.done} open` : '', onselect: () => issues.archive(l) }])
	];
	// Drag a lane's row onto another's to put it there; Alt+Up/Down moves it by one.
	let dragging = $state<Group>();
	function laneKey(e: KeyboardEvent, repo: string, l: Group) {
		if (!e.altKey || (e.key !== 'ArrowUp' && e.key !== 'ArrowDown')) return;
		e.preventDefault();
		const at = issues.liveLanes(repo).findIndex((x) => x.id === l.id);
		void issues.move(l, Math.max(0, at + (e.key === 'ArrowUp' ? -1 : 1)));
	}
	function laneDrop(e: DragEvent, repo: string, onto: Group) {
		e.preventDefault();
		const l = dragging;
		dragging = undefined;
		if (!l || l.id === onto.id) return;
		void issues.move(l, issues.liveLanes(repo).findIndex((x) => x.id === onto.id));
	}
	/** The board's four columns, even, each wide enough for a card: the board scrolls sideways when the window is narrower. */
	const columnsTemplate = 'repeat(4, minmax(280px, 1fr))';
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
		{#if compact(c.goal?.stats ?? c.issue?.stats, issues.now)}<span class="font-mono text-[11px]" data-testid="stats-line" title="Time in its current state, lead and cycle time">{compact(c.goal?.stats ?? c.issue?.stats, issues.now)}</span>{/if}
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
			{#if c.phase.prUrl}<a class="underline" href={issues.phasePr(c.phase.prUrl)}>{c.phase.line}</a>{:else}{c.phase.line}{/if}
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
		<a class="text-[13px] leading-snug font-medium text-foreground hover:underline" href={issues.href(c)}>{c.title}</a>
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
			<a class="text-[14px] leading-snug text-foreground hover:underline" href={issues.href(c)}>{c.title}</a>
			{@render meta(c)}
			{@render extras(c)}
		</span>
		{#if group === 'queue'}{@render toQueue(c)}{:else if group === 'goal'}{@render toGoal(c)}{:else if group === 'queued'}{@render inQueue(c)}{:else}<span class="pt-0.5 text-[12px] whitespace-nowrap text-muted-foreground" title="Last change">{issues.now ? short(issues.now - c.updated) : ''}</span>{/if}
	</li>
{/snippet}

{#snippet toQueue(c: Card)}
	<!-- Only a ready issue queues: an approved goal whose issue isn't marked yet asks for the mark first. -->
	{#if c.issue?.ready}
		<button type="button" class={btn('secondary')} disabled={issues.busy} onclick={press(() => issues.queue(c))}>{c.goal?.progress === 'ready' ? 'Queue' : 'Queue as one-shot'}</button>
	{:else}
		<button type="button" class={btn('secondary')} disabled={issues.busy} onclick={press(() => issues.markReady(c))}>Mark ready for work</button>
	{/if}
{/snippet}

{#snippet toGoal(c: Card)}
	<!-- Its page starts the setup, with the CLI the reader picks; one in setup has its goal on its page. -->
	{#if c.goal?.progress === 'setup'}
		<span class="pt-0.5 text-[12px] whitespace-nowrap text-muted-foreground">Being set up</span>
	{:else}
		<a class={btn('secondary')} href="{resolve('/local/issue')}?id={encodeURIComponent(c.issue?.id ?? '')}">Set up its goal</a>
	{/if}
{/snippet}

{#snippet inQueue(c: Card)}
	{@const q = issues.queued(c)}
	<span class="flex flex-col items-end gap-1 text-[12px] whitespace-nowrap text-muted-foreground">
		<a class="hover:underline" href={resolve('/work')}>{q.place}</a>
		<span data-testid="queued-agent">{q.agent}</span>
	</span>
{/snippet}

{#snippet readyGroups()}
	{#each READY as g (g.id)}
		{@const list = issues.readyIn(g.id)}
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
	{#if total > issues.limitOf(key)}
		<div class="flex items-center gap-3 px-2 pb-2 {issues.view === 'list' ? 'pt-2 pl-4' : ''}">
			<button type="button" class={btn('ghost')} onclick={() => issues.showMore(key)}>Show {Math.min(FIRST, total - issues.limitOf(key))} more</button>
			<button type="button" class="text-[12px] text-muted-foreground underline hover:text-foreground" onclick={() => issues.showAll(key)}>Show all ({total})</button>
		</div>
	{/if}
{/snippet}

{#snippet editor(repo: string, id?: bigint)}
	{#if issues.editing && issues.editing.repo === repo && issues.editing.id === id}
		{@const e = issues.editing}
		<form
			class="sticky left-0 flex w-[100cqw] items-start gap-2 bg-background py-2 pr-3 pl-6"
			data-testid="lane-editor"
			onsubmit={press(() => issues.save())}
		>
			{#if e.what === 'goal'}
				<!-- svelte-ignore a11y_autofocus -->
				<textarea class="{textarea} w-[480px]" aria-label="{issues.noun} goal (markdown)" bind:value={e.value} autofocus></textarea>
			{:else if e.what === 'due'}
				<!-- Required: a half-typed date reads as empty, and must not clear the day. The menu clears it. -->
				<!-- svelte-ignore a11y_autofocus -->
				<input class="{input} w-44" type="date" required aria-label="Due date" bind:value={e.value} autofocus />
			{:else}
				<!-- svelte-ignore a11y_autofocus -->
				<input class="{input} w-64" aria-label={e.what === 'new' ? `New ${issues.noun.toLowerCase()} name` : `${issues.noun} name`} bind:value={e.value} autofocus />
			{/if}
			<button type="submit" class={btn()} disabled={issues.busy}>Save</button>
			<button type="button" class={btn('ghost')} onclick={() => (issues.editing = undefined)}>Cancel</button>
		</form>
	{/if}
{/snippet}

{#snippet groups(repo: string)}
	<!-- An initiative per group, folded on its name; its cards in the same four columns. -->
	{@render editor(repo)}
	{#each issues.initiativesOf(repo) as initiative (initiative)}
		{@const key = issues.key(repo, initiative)}
		{@const l = issues.laneNamed(repo, initiative)}
		<!-- Outside the details: a folded one draws nothing but its summary. So is the editor, while it is folded. -->
		{#if l}<Menu bind:open={() => menuOpen === key, (o) => (menuOpen = o ? key : '')} anchor={menuAnchors[key]} align="end" items={laneItems(repo, l)} />{/if}
		<details
			open={issues.isOpen(key)}
			class="group/initiative scroll-mt-[26px] {issues.view === 'list' ? 'mx-3 mt-2 overflow-hidden rounded-lg border border-border bg-card' : 'border-b border-[var(--ds-line)] last:border-b-0'}"
			data-testid="initiative"
			id={l && issues.byMilestone ? `milestone-${l.id}` : undefined}
		>
			<summary
				onclick={(e) => flip(e, () => issues.flip(key))}
				onkeydown={(e) => l && laneKey(e, repo, l)}
				draggable={!!l}
				ondragstart={() => (dragging = l)}
				ondragover={(e) => l && dragging && e.preventDefault()}
				ondrop={(e) => l && laneDrop(e, repo, l)}
				aria-keyshortcuts={l ? 'Alt+ArrowUp Alt+ArrowDown' : undefined}
				class="flex cursor-pointer list-none items-center gap-2 pr-3 hover:bg-muted [&::-webkit-details-marker]:hidden {issues.view === 'list' ? 'h-10 bg-card pl-3 group-open/initiative:border-b group-open/initiative:border-[var(--ds-line)]' : 'sticky left-0 h-7 w-[100cqw] bg-background pl-6'}"
				data-testid="lane-row"
			>
				<Icon name="chevron-down" size={12} class="flex-none text-muted-foreground transition-transform group-[:not([open])]/initiative:-rotate-90" />
				{#if l && !issues.byMilestone}
					<a class="font-sans text-[12px] font-medium text-foreground hover:underline" href="{resolve('/lane')}?id={l.id}" data-testid="lane-name">{initiative}</a>
				{:else}
					<span class="font-sans text-[12px] font-medium text-foreground" data-testid="lane-name">{initiative}</span>
				{/if}
				<span class="font-mono text-[11px] text-[var(--ds-meta)]" title="Open issues: not done or parked">{issues.openIn(repo, initiative)} open</span>
				{#if issues.view === 'board' && issues.inLane('parked', repo, initiative).length}
					<button
						type="button"
						class="font-mono text-[11px] text-[var(--ds-meta)] underline-offset-2 hover:text-foreground hover:underline aria-expanded:text-foreground"
						aria-expanded={issues.openParked.includes(key)}
						onclick={() => issues.toggleParked(key)}
						>{issues.inLane('parked', repo, initiative).length} parked</button
					>
				{/if}
				{#if l}
					{#if laneLine(l.goal)}<span class="min-w-0 truncate font-sans text-[12px] text-muted-foreground" data-testid="lane-goal" title={l.goal}>{laneLine(l.goal)}</span>{/if}
					<span class="ml-auto flex flex-none items-center gap-2 font-mono text-[11px] text-[var(--ds-meta)]">
						{#if issues.byMilestone && finished(l)}<button type="button" class={btn('ghost')} aria-label="Mark complete: {initiative}" disabled={issues.busy} onclick={press(() => issues.complete(l))}>Mark complete</button>{/if}
						<span data-testid="lane-progress">{l.done} of {l.total}</span>
						<span class="w-20"><ProgressBar value={l.total ? (100 * l.done) / l.total : 0} label="{initiative}: {l.done} of {l.total} done" /></span>
						{#if l.due}<span class={l.done < l.total && overdue(l.due) ? toneText('danger') : ''} data-testid="milestone-due">{l.done < l.total && overdue(l.due) ? 'overdue, ' : ''}due {dueDate(l.due)}</span>{/if}
						{#if l.ageMs !== undefined}<span data-testid="lane-age" title="Since the lane was made">{short(Number(l.ageMs))} old</span>{/if}
						{#if l.leadMs}<span data-testid="lane-lead" title="From the lane's making to its last issue's close">lead {short(Number(l.leadMs))}</span>{/if}
						<button
							type="button"
							class={btn('ghost')}
							aria-haspopup="menu"
							aria-label="{issues.noun} actions: {initiative}"
							bind:this={menuAnchors[key]}
							onclick={() => (menuOpen = key)}><Icon name="chevron-down" size={12} /></button
						>
					</span>
				{/if}
			</summary>
			{#if l && issues.isOpen(key)}{@render editor(repo, l.id)}{/if}
			{#if issues.view === 'list'}
				{@const all = issues.inTab(repo, initiative)}
				{@const k = `${key}\n${issues.tab}`}
				{#if all.length}
					<ul class="m-0 list-none pl-0" aria-label="{issues.byMilestone && finished(l) ? 'Done' : issues.tabOf.label} · {folderName(repo)} · {initiative}">
						{#each all.slice(0, issues.limitOf(k)) as c (c.key)}{@render row(c)}{/each}
					</ul>
					{@render more(k, all.length)}
				{/if}
				{#if issues.tab === 'done' && !issues.query.trim() && issues.olderDone(repo, initiative)}
					<button type="button" class="{btn('ghost')} mb-2 ml-4" onclick={() => (issues.allDone = !issues.allDone)}>{issues.allDone ? 'Last 14 days' : `Show all (${issues.olderDone(repo, initiative)} older)`}</button>
				{/if}
			{:else}
			{#if issues.openIn(repo, initiative)}
			<div class="grid" style:grid-template-columns={columnsTemplate}>
				{#each COLUMNS as col, i (col.lane)}
					{@const all = issues.inLane(col.lane, repo, initiative)}
					{@const k = `${key}\n${col.lane}`}
					<section class="flex min-w-0 flex-col {i ? 'border-l border-[var(--ds-line)]' : ''}" aria-label="{col.title} · {folderName(repo)} · {initiative}">
						<ul class="m-0 grid list-none content-start gap-2 p-2">
							{#each all.slice(0, issues.limitOf(k)) as c (c.key)}{@render card(c)}{/each}
						</ul>
						{@render more(k, all.length)}
					</section>
				{/each}
			</div>
			{:else if issues.finishedIn(repo, initiative).length}
				{@render wideCards(issues.finishedIn(repo, initiative), `${key}\ndone`, `Done · ${folderName(repo)} · ${initiative}`)}
			{/if}
			{@render parkedCards(repo, initiative, key)}
			{/if}
		</details>
		{#if l && !issues.isOpen(key)}{@render editor(repo, l.id)}{/if}
	{/each}
{/snippet}

{#snippet parkedCards(repo: string, initiative: string, key: string)}
	<!-- A lane's parked cards, opened from its header's "n parked": three at first, like every lane. -->
	{@const list = issues.inLane('parked', repo, initiative)}
	{#if issues.openParked.includes(key) && list.length}{@render wideCards(list, `${key}\nparked`, `Parked · ${folderName(repo)} · ${initiative}`)}{/if}
{/snippet}

{#snippet wideCards(list: Card[], k: string, label: string)}
	<!-- Cards with no column of their own, across the board. -->
	<div class="border-t border-[var(--ds-line)]">
		<ul class="m-0 grid list-none grid-cols-[repeat(auto-fill,minmax(220px,1fr))] gap-2 p-3" aria-label={label}>
			{#each list.slice(0, issues.limitOf(k)) as c (c.key)}{@render card(c)}{/each}
		</ul>
		{@render more(k, list.length)}
	</div>
{/snippet}

{#snippet completedMilestones()}
	<!-- Rows in the list and on the board: what is finished has no column. -->
	<details open={issues.completedOpen()} class="sticky left-0 w-[100cqw] border-t border-[var(--ds-line)] {issues.view === 'list' ? 'mt-2' : ''}" data-testid="completed-milestones">
		<summary onclick={(e) => flip(e, () => issues.flipCompleted())} class="{paneTitle} cursor-pointer border-b-0">Completed <span class="text-[var(--ds-meta)]">{issues.completed.length}</span></summary>
		{#if issues.completedOpen()}
			{#each issues.completed as m (m.id)}
				{@const all = issues.completedIn(m)}
				{@const k = `completed\n${m.id}`}
				<details open={issues.completedOpen(m)} id="milestone-{m.id}" class="group/completed mx-3 mb-2 scroll-mt-[26px] overflow-hidden rounded-lg border border-border bg-card" data-testid="completed-milestone">
					<summary onclick={(e) => flip(e, () => issues.flipCompleted(m))} class="flex h-10 cursor-pointer list-none items-center gap-2 px-3 hover:bg-muted [&::-webkit-details-marker]:hidden">
						<Icon name="chevron-down" size={12} class="flex-none text-muted-foreground transition-transform group-[:not([open])]/completed:-rotate-90" />
						<span class="min-w-0 truncate font-sans text-[12px] font-medium text-foreground" data-testid="completed-name">{m.name}</span>
						<span class="ml-auto flex flex-none items-center gap-2 font-mono text-[11px] text-[var(--ds-meta)]">
							<span data-testid="completed-on">completed {dayOf(Number(m.completedMs))}</span>
							<span>{m.done} of {m.total}</span>
							<button type="button" class={btn('ghost')} aria-label="Reopen: {m.name}" disabled={issues.busy} onclick={press(() => issues.reopen(m))}>Reopen</button>
						</span>
					</summary>
					{#if issues.completedOpen(m)}
						{#if all.length}
							<ul class="m-0 list-none border-t border-[var(--ds-line)] pl-0" aria-label="Completed · {m.name}">
								{#each all.slice(0, issues.limitOf(k)) as c (c.key)}{@render row(c)}{/each}
							</ul>
							{@render more(k, all.length)}
						{:else}
							<p class="m-0 border-t border-[var(--ds-line)] px-4 py-2.5 text-[13px] text-muted-foreground">No issue to show.</p>
						{/if}
					{/if}
				</details>
			{/each}
		{/if}
	</details>
{/snippet}

<div class="grid h-full min-h-0 grid-cols-[minmax(0,1fr)] grid-rows-[auto_auto_minmax(0,1fr)]">
	<Toolbar title="Issues">
		<SearchField label="Search issues" placeholder="Search issues" width="280px" bind:value={issues.query} />
		<div class="flex items-center gap-1" role="group" aria-label="Type">
			{#each TYPES as t (t.id)}
				<button type="button" class={btn('ghost')} aria-pressed={issues.types.includes(t.id)} onclick={() => issues.toggleType(t.id)}>{t.label}</button>
			{/each}
		</div>
		<SegmentedControl label="View" items={[{ id: 'list', label: 'List' }, { id: 'board', label: 'Board' }]} value={issues.view} onchange={(v: string) => issues.setView(v)} />
		<button type="button" class={btn('ghost')} onclick={() => issues.foldAll(true)}>Fold all</button>
		<button type="button" class={btn('ghost')} onclick={() => issues.foldAll(false)}>Unfold all</button>
	</Toolbar>
	<div>
		{#if issues.error}<Banner tone="danger" icon="alert">{issues.error}</Banner>{/if}
		{#if issues.view === 'board' && issues.query.trim() && issues.doneCount}
			<!-- Done has no column: a search says what it found there, and goes to it. -->
			<button
				type="button"
				class="mx-3 my-2 text-[12px] text-muted-foreground underline hover:text-foreground"
				onclick={() => issues.showIn('done')}>{issues.doneCount} more in Done</button
			>
		{/if}
		<div class="px-3 pt-2"><PRTabs label="Group issues by" bind:value={issues.by} items={GROUPINGS} onchange={(v: string) => issues.setBy(v)} /></div>
		{#if issues.view === 'list'}<div class="px-3 pt-2"><PRTabs label="Issue states" bind:value={issues.tab} items={issues.tabItems} /></div>{/if}
	</div>
	<!-- Empty only when no section is drawn: the Milestones tab has its own with no issue at all. -->
	{#if issues.toDo}
		<div class="min-h-0 overflow-auto pb-3">
			{#if issues.queueError}<Banner tone="danger" icon="alert">{issues.queueError}</Banner>{/if}
			{#if issues.loaded && issues.queues}{@render readyGroups()}{/if}
		</div>
	{:else if issues.empty}
		<EmptyState title={issues.empty.title} text={issues.empty.text}>
			{#if issues.types.length}<button type="button" class={btn()} onclick={() => issues.setTypes([])}>Clear filter</button>{/if}
		</EmptyState>
	{:else}
		<!-- The columns head the board once; each repository is a swimlane under them, folded on its name. -->
		<div class="@container min-h-0 overflow-auto">
			<div class={issues.view === 'board' ? 'min-w-[1120px]' : 'pb-3'}>
				{#if issues.view === 'board'}
					<div class="sticky top-0 z-[1] grid bg-background" style:grid-template-columns={columnsTemplate}>
						{#each COLUMNS as col, i (col.lane)}
							<h2 class="{paneTitle} {i ? 'border-l' : ''}">{col.title} <span class="text-[var(--ds-meta)]">{issues.inLane(col.lane).length}</span></h2>
						{/each}
					</div>
				{/if}
				{#if issues.byMilestone}
					{#each issues.repos as repo (repo)}
						<div data-testid="swimlane" id={repo}>
							<div class="sticky left-0 flex h-8 w-[100cqw] items-center justify-end border-b border-[var(--ds-line)] bg-[var(--ds-panel)] px-3">
								<button type="button" class={btn('ghost')} onclick={() => issues.edit({ repo, what: 'new', value: '' })}>New milestone</button>
							</div>
							{@render groups(repo)}
						</div>
					{/each}
					{#if issues.completed.length}{@render completedMilestones()}{/if}
				{:else}
				{#each issues.repos as repo (repo)}
					<!-- The raw path: the router decodes a link's #fragment before it looks the id up. -->
					<details
						open={issues.isOpen(repo)}
						id={repo}
						class="group scroll-mt-[26px] border-b border-border"
						data-testid="swimlane"
					>
						<!-- As wide as the visible board and held at its left, so the chevron stays in view when the board scrolls sideways. -->
						<summary onclick={(e) => flip(e, () => issues.flip(repo))} class="sticky left-0 flex h-8 w-[100cqw] cursor-pointer list-none items-center gap-2.5 border-b border-[var(--ds-line)] bg-[var(--ds-panel)] px-3 hover:bg-muted [&::-webkit-details-marker]:hidden">
							<span class="font-sans text-[13px] font-medium text-foreground">{folderName(repo)}</span>
							<span class="min-w-0 truncate font-mono text-[12px] text-muted-foreground" title={repo}>{repo}</span>
							<span class="ml-auto flex flex-none items-center gap-2">
								<!-- Orchestrate is switched on the Work queue page. -->
								<button type="button" class={btn('ghost')} data-testid="new-lane" onclick={() => issues.edit({ repo, what: 'new', value: '' }, repo)}>New lane</button>
								{#if issues.orchestrating(repo)}
									<a class="font-mono text-[12px] text-muted-foreground hover:underline" data-testid="orchestrating" href="{resolve('/work')}#{encodeURIComponent(repo)}">Orchestrating</a>
								{/if}
							</span>
							<!-- Down while open, right while folded: the row says it folds. -->
							<Icon name="chevron-down" size={14} class="flex-none text-muted-foreground transition-transform group-[:not([open])]:-rotate-90" />
						</summary>
						{@render groups(repo)}
						{#if issues.archivedIssues(repo).length}
							{@const gone = issues.archivedIssues(repo)}
							<details open={!!issues.query.trim()} class="border-t border-[var(--ds-line)]" data-testid="archived-issues">
								<summary class="{paneTitle} sticky left-0 w-[100cqw] cursor-pointer border-b-0 pl-6">Archived issues <span class="text-[var(--ds-meta)]">{gone.length}</span></summary>
								<ul class="m-0 grid list-none gap-1 py-2 pr-3 pl-6">
									{#each gone as i (i.id)}
										<li class="flex items-center gap-2 font-sans text-[12px]">
											{#if i.key}<span class="font-mono text-[11px] text-muted-foreground">{i.key}</span>{/if}
											<!-- eslint-disable-next-line svelte/no-navigation-without-resolve -- issueHref() resolves the route -->
											<a class="min-w-0 truncate text-foreground hover:underline" href={issues.issueHref(i.id)}>{i.title}</a>
										</li>
									{/each}
								</ul>
							</details>
						{/if}
						{#if issues.archivedOf(repo).length}
							{@const archived = issues.archivedOf(repo)}
							<details class="border-t border-[var(--ds-line)]" data-testid="archived-lanes">
								<summary class="{paneTitle} sticky left-0 w-[100cqw] cursor-pointer border-b-0 pl-6">Archived lanes <span class="text-[var(--ds-meta)]">{archived.length}</span></summary>
								<ul class="m-0 grid list-none gap-1 py-2 pr-3 pl-6">
									{#each archived as a (a.id)}
										<li class="flex items-center gap-2 font-sans text-[12px] text-muted-foreground" data-testid="archived-lane">
											<span class="text-foreground">{a.name}</span>
											<span class="font-mono text-[11px]">{a.done} of {a.total}</span>
											<button type="button" class={btn('ghost')} onclick={press(() => issues.restore(a))}>Restore</button>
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
