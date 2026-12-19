<script lang="ts" generics="Row extends PullRequestData">
	// The queue as cards: the title on its own line, everything else on the next, the briefing under it. It fits beside the
	// terminal dock, where columns would squeeze the title. A sort bar stands in for column headers. Like QueueTable it is a
	// projection: the caller owns the rows and sorting.
	import { emptyBox, emptyText, emptyTitle, focusRing, groupRow, sortBtn, starBtn, toneText } from '../classes.ts';
	import Badge from './Badge.svelte';
	import { prKey } from '../pr.ts';
	import type { PullRequestData, QueueGroup, Tone } from '../types.ts';
	import type { Snippet } from 'svelte';

	let {
		rows,
		groups,
		sorts,
		sort = $bindable({ key: 'priority', dir: 'asc' as 'asc' | 'desc' }),
		selected,
		expanded,
		onOpen,
		onSelect,
		onExpand,
		onStar,
		onSort,
		emptyTitle: emptyTitleText = 'No PRs match.',
		emptyText: emptyTextValue = 'Clear a filter, or widen the search. Nothing here is hidden by Anvil itself.',
		actions,
		briefingDetail,
		briefings = true,
		grouped = false
	}: {
		rows: Row[];
		/** When grouped, the caller supplies the bands; `rows` is ignored. */
		groups?: QueueGroup<Row>[];
		/** The sort bar's choices, in order. */
		sorts: { key: string; label: string }[];
		sort?: { key: string; dir: 'asc' | 'desc' };
		/** The selected row's `prKey`. */
		selected?: string | null;
		/** The row whose briefing detail is open. */
		expanded?: string | null;
		/** A title without `href` is a button that calls this. */
		onOpen?: (row: Row) => void;
		onSelect?: (row: Row) => void;
		onExpand?: (row: Row) => void;
		onStar?: (row: Row) => void;
		/** A sort was clicked: the sort it asks for. */
		onSort?: (sort: { key: string; dir: 'asc' | 'desc' }) => void;
		emptyTitle?: string;
		emptyText?: string;
		/** The row's actions (Snooze, Mute…), shown on hover or selection. */
		actions?: Snippet<[Row]>;
		/** More in an open briefing, after its text (a Brief button, the model). */
		briefingDetail?: Snippet<[Row]>;
		/** Each card's briefing line and its detail; off, neither shows (Anvil's Quiet mode). */
		briefings?: boolean;
		grouped?: boolean;
	} = $props();

	const shown = $derived(grouped && groups ? groups.flatMap((g) => g.rows) : rows);

	function sortBy(key: string) {
		sort = { key, dir: sort.key === key && sort.dir === 'asc' ? 'desc' : 'asc' };
		onSort?.(sort);
	}

	function checksTone(row: Row): Tone {
		const c = row.checks;
		if (!c || !c.total) return 'muted';
		return c.failed ? 'danger' : c.running ? 'warn' : 'ok';
	}

	function briefingText(row: Row): string {
		const b = row.briefing;
		if (!b) return 'No briefing';
		if (b.status === 'generating') return 'Briefing…';
		if (b.status === 'queued') return 'Waiting to be briefed';
		if (b.status === 'failed') return 'Briefing failed';
		if (b.summary) return (b.stale ? '⟳ ' : '') + b.summary;
		return 'No briefing';
	}
</script>

<div class="min-h-0 overflow-auto">
	<div class="sticky top-0 z-[1] flex flex-wrap items-center gap-x-2 gap-y-1 border-b border-[var(--ds-line)] bg-[var(--ds-panel)] px-3 py-1.5 font-sans text-[12px] text-muted-foreground" role="group" aria-label="Sort">
		<span>Sort</span>
		{#each sorts as by (by.key)}
			<button type="button" class="{sortBtn} {sort.key === by.key ? 'text-foreground' : ''}" aria-pressed={sort.key === by.key} onclick={() => sortBy(by.key)}>
				{by.label}
				{#if sort.key === by.key}<span class="ml-0.5 text-[9px]">{sort.dir === 'asc' ? '▲' : '▼'}</span>{/if}
			</button>
		{/each}
	</div>
	{#if grouped && groups}
		{#each groups as group (group.label)}
			<h2 class="{groupRow} flex h-6 items-center px-3">{group.label} ({group.count ?? group.rows.length})</h2>
			<ul class="m-0 list-none p-0">
				{#each group.rows as row (prKey(row))}{@render card(row)}{/each}
			</ul>
		{/each}
	{:else}
		<ul class="m-0 list-none p-0">
			{#each rows as row (prKey(row))}{@render card(row)}{/each}
		</ul>
	{/if}
	{#if !shown.length}
		<div class={emptyBox}>
			<h2 class={emptyTitle}>{emptyTitleText}</h2>
			<p class={emptyText}>{emptyTextValue}</p>
		</div>
	{/if}
</div>

{#snippet card(row: Row)}
	{@const isSelected = selected === prKey(row)}
	<!-- svelte-ignore a11y_click_events_have_key_events, a11y_no_noninteractive_element_interactions -->
	<li
		class="group relative flex gap-2 border-b border-[var(--ds-line)] px-3 py-2 hover:bg-muted/30 {isSelected ? 'bg-[var(--ds-selection)] shadow-[inset_2px_0_0_var(--primary)]' : ''}"
		data-testid="queue-row"
		data-url={row.url}
		data-number={row.number}
		data-selected={isSelected || undefined}
		onclick={() => onSelect?.(row)}
	>
		<button
			type="button"
			class="{starBtn} self-start"
			aria-pressed={row.starred}
			aria-label={row.starred ? `Unstar #${row.number}` : `Star #${row.number}`}
			onclick={(event) => {
				event.stopPropagation();
				onStar?.(row);
			}}>{row.starred ? '★' : '☆'}</button
		>
		<div class="flex min-w-0 flex-1 flex-col gap-1">
			<div class="flex min-w-0 items-center gap-1.5">
				{#if row.unread}<span class="size-1.5 flex-none rounded-full bg-primary" title={row.unread} data-testid="unread"><span class="sr-only">{row.unread}</span></span>{/if}
				{#if row.href}
					<!-- No stopPropagation: the app's router listens for link clicks on the document. -->
					<a href={row.href} class="min-w-0 truncate font-medium text-foreground hover:underline {focusRing}" onclick={() => onOpen?.(row)}>{row.title}</a>
				{:else}
					<button
						type="button"
						class="min-w-0 truncate border-0 bg-transparent p-0 text-left font-medium text-foreground hover:underline {focusRing}"
						onclick={(event) => {
							event.stopPropagation();
							onSelect?.(row);
							onOpen?.(row);
						}}>{row.title}</button
					>
				{/if}
				{#if row.url?.startsWith('http')}
					<a href={row.url} target="_blank" rel="noreferrer" class="flex-none text-muted-foreground hover:text-foreground" aria-label="Open #{row.number} in Forgejo" onclick={(event) => event.stopPropagation()}>↗</a>
				{/if}
				<span class="ml-auto flex flex-none items-center gap-1 whitespace-nowrap pl-2 text-[12px] text-muted-foreground">
					{#if row.stale}<Badge tone="warn" title="Waiting longer than the lane's threshold">stale</Badge>{/if}
					<span title="Updated">{row.age}</span>
				</span>
			</div>
			<div class="flex min-w-0 flex-wrap items-center gap-x-1.5 gap-y-1 font-mono text-[10px] leading-none text-muted-foreground">
				<span>#{row.number}</span>
				<span title="Repository">· {row.repo}</span>
				<span title="Author">· {row.author}</span>
				{#if row.role}<span>· {row.role}</span>{/if}
				{#if row.draft}<span>· draft</span>{/if}
				{#if row.conflict}<span class="text-[var(--ds-danger)]">· Conflicts</span>{/if}
				{#each (row.labels ?? []).slice(0, 3) as label (label)}<span class="rounded-[var(--ds-radius)] border border-border px-1">{label}</span>{/each}
				{#if row.unread}<span>· new since you read</span>{/if}
				<span class="ml-1 inline-flex items-center gap-1.5" title={row.review.details?.join('\n') || row.review.label}>
					<Badge tone={row.review.tone}>{row.review.label}</Badge>
					{#if row.checks && row.checks.total}
						<!-- Plain text, coloured by state: amber while some still run, red when one fails. -->
						<span
							class="text-[11px] {toneText(checksTone(row))}"
							title="Checks: {row.checks.passed} of {row.checks.total} passed{row.checks.running ? ', some still running' : ''}{row.checks.failed ? `, ${row.checks.failed} failing` : ''}"
							>{row.checks.passed}/{row.checks.total}</span
						>
					{:else}
						<span>no checks</span>
					{/if}
				</span>
				<span class="ml-1 whitespace-nowrap text-[11px]" title="Lines added and removed"
					><span class="text-[var(--ds-success)]">+{row.add}</span> <span class="text-[var(--ds-danger)]">−{row.del}</span></span
				>
			</div>
			{#if row.backLine}<div class="truncate font-sans text-[11px] leading-none text-[var(--ds-info)]">{row.backLine}</div>{/if}
			{#if briefings}
			<div class="flex min-w-0" data-testid="briefing">
				<button
					type="button"
					class="max-w-full truncate border-0 bg-transparent px-0 text-left font-sans text-[12px] text-muted-foreground hover:text-foreground"
					aria-expanded={expanded === prKey(row)}
					title={briefingText(row)}
					onclick={(event) => {
						event.stopPropagation();
						onExpand?.(row);
					}}>{briefingText(row)}</button
				>
			</div>
			<!-- The briefing opens inside its card, under the line that opened it. -->
			{#if expanded === prKey(row)}
				<div class="mt-1 max-w-[720px] rounded-md border border-[var(--ds-line)] bg-[var(--ds-panel)] px-2.5 py-2" data-testid="briefing-row">
					<div data-testid="briefing-detail">
						{#if row.briefing?.summary}<p class="m-0 mb-2 whitespace-pre-wrap font-sans text-[12px] leading-[1.5]">{row.briefing.summary}</p>{/if}
						{#if row.briefing?.error}
							<p class="m-0 mb-2 font-sans text-[12px] text-[var(--ds-danger)]">{row.briefing.error}</p>
						{:else if !row.briefing?.summary}
							<p class="m-0 mb-2 font-sans text-[12px] text-muted-foreground">No briefing yet.</p>
						{/if}
						{#if row.briefing?.systems?.length}
							<div class="mb-2 flex flex-wrap gap-1">
								{#each row.briefing.systems as system (system)}<span class="rounded-[var(--ds-radius)] border border-border px-1.5 font-sans text-[11px]">{system}</span>{/each}
							</div>
						{/if}
						{#if row.briefing?.priorities?.length}
							<ul class="m-0 mb-2 list-disc pl-4 font-sans text-[12px] text-muted-foreground">
								{#each row.briefing.priorities as priority (priority)}<li>{priority}</li>{/each}
							</ul>
						{/if}
						{#if briefingDetail}{@render briefingDetail(row)}{/if}
					</div>
				</div>
			{/if}
			{/if}
		</div>
		{#if actions}
			<!-- Snooze and Mute over the card's right edge, on hover or selection: no column holds room for them. -->
			<div class="absolute top-1.5 right-14 hidden items-center gap-1 rounded-md border border-border bg-card px-1 py-0.5 shadow-sm group-hover:flex group-focus-within:flex group-data-selected:flex">
				{@render actions(row)}
			</div>
		{/if}
	</li>
{/snippet}
