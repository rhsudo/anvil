<script lang="ts">
	// The queue as a compact grid of 40px rows: sticky mono headers, sortable columns, group bands, a detail row that opens on
	// demand, and actions that appear on hover or selection. It is a projection: the caller owns the rows and sorting.
	import {
		emptyBox,
		emptyText,
		emptyTitle,
		grid,
		gridCell,
		gridHead,
		gridWrap,
		groupRow,
		link,
		rowActions,
		sortBtn,
		starBtn,
		focusRing,
		toneText
	} from '../classes.ts';
	import Badge from './Badge.svelte';
	import { prKey } from '../pr.ts';
	import type { PullRequestData, Tone } from '../types.ts';
	import type { Snippet } from 'svelte';

	export interface QueueColumn {
		id: string;
		label: string;
		/** A column that sorts by this key shows its arrow when it is the active one. */
		sortKey?: string;
		width?: string;
		align?: 'left' | 'right';
	}

	export interface QueueGroup {
		label: string;
		rows: PullRequestData[];
	}

	let {
		columns,
		rows,
		groups,
		sort = $bindable({ key: 'priority', dir: 'asc' as 'asc' | 'desc' }),
		selected,
		expanded,
		onOpen,
		onSelect,
		onExpand,
		onStar,
		onSnooze,
		onMute,
		emptyTitle: emptyTitleText = 'No PRs match.',
		emptyText: emptyTextValue = 'Clear a filter, or widen the search. Nothing here is hidden by Anvil itself.',
		rowActions: rowActionsSnippet,
		grouped = false
	}: {
		columns: QueueColumn[];
		rows: PullRequestData[];
		/** When grouped, the caller supplies the bands; `rows` is ignored. */
		groups?: QueueGroup[];
		sort?: { key: string; dir: 'asc' | 'desc' };
		/** The selected row's `prKey`. */
		selected?: string | null;
		/** The row whose briefing detail is open. */
		expanded?: string | null;
		onOpen?: (row: PullRequestData) => void;
		onSelect?: (row: PullRequestData) => void;
		onExpand?: (row: PullRequestData) => void;
		onStar?: (row: PullRequestData) => void;
		onSnooze?: (row: PullRequestData, anchor: HTMLElement) => void;
		onMute?: (row: PullRequestData) => void;
		emptyTitle?: string;
		emptyText?: string;
		/** Extra per-row actions, placed after the built-in ones. */
		rowActions?: Snippet<[PullRequestData]>;
		grouped?: boolean;
	} = $props();

	const shown = $derived(grouped && groups ? groups.flatMap((g) => g.rows) : rows);

	function sortBy(column: QueueColumn) {
		if (!column.sortKey) return;
		sort = { key: column.sortKey, dir: sort.key === column.sortKey && sort.dir === 'asc' ? 'desc' : 'asc' };
	}

	function checksTone(row: PullRequestData): Tone {
		const c = row.checks;
		if (!c || !c.total) return 'muted';
		return c.failed ? 'danger' : c.running ? 'warn' : 'ok';
	}

	function checksText(row: PullRequestData): string {
		const c = row.checks;
		if (!c || !c.total) return 'no checks';
		return `${c.passed}/${c.total}${c.running ? ' ···' : ''}`;
	}

	function briefingText(row: PullRequestData): string {
		const b = row.briefing;
		if (!b) return 'No briefing';
		if (b.status === 'generating') return 'Briefing…';
		if (b.status === 'queued') return 'Waiting to be briefed';
		if (b.status === 'failed') return 'Briefing failed';
		if (b.summary) return (b.stale ? '⟳ ' : '') + b.summary;
		return 'No briefing';
	}
</script>

<div class={gridWrap}>
	<table class="{grid} table-fixed min-w-[900px]">
		<colgroup>
			{#each columns as column (column.id)}
				<col style:width={column.width ?? 'auto'} />
			{/each}
		</colgroup>
		<thead>
			<tr>
				{#each columns as column (column.id)}
					<th
						class={gridHead}
						class:text-right={column.align === 'right'}
						aria-sort={column.sortKey && sort.key === column.sortKey ? (sort.dir === 'asc' ? 'ascending' : 'descending') : undefined}
					>
						{#if column.sortKey}
							<button type="button" class={sortBtn} onclick={() => sortBy(column)}>
								{column.label}
								{#if sort.key === column.sortKey}<span class="ml-0.5 text-[9px]">{sort.dir === 'asc' ? '▲' : '▼'}</span>{/if}
							</button>
						{:else}
							{column.label}
						{/if}
					</th>
				{/each}
			</tr>
		</thead>
		<tbody>
			{#if grouped && groups}
				{#each groups as group (group.label)}
					<tr class={groupRow}>
						<td colspan={columns.length} class="h-6 px-2">{group.label} · {group.rows.length}</td>
					</tr>
					{#each group.rows as row (prKey(row))}
						{@render dataRow(row)}
					{/each}
				{/each}
			{:else}
				{#each rows as row (prKey(row))}
					{@render dataRow(row)}
				{/each}
			{/if}
			{#if !shown.length}
				<tr>
					<td colspan={columns.length}>
						<div class={emptyBox}>
							<h2 class={emptyTitle}>{emptyTitleText}</h2>
							<p class={emptyText}>{emptyTextValue}</p>
						</div>
					</td>
				</tr>
			{/if}
		</tbody>
	</table>
</div>

{#snippet dataRow(row: PullRequestData)}
	{@const isSelected = selected === prKey(row)}
	<tr
		class="group cursor-default"
		data-row="on"
		data-number={row.number}
		aria-selected={isSelected}
		tabindex="-1"
		onclick={() => {
			onSelect?.(row);
			onOpen?.(row);
		}}
	>
		{#each columns as column (column.id)}
			<td
				class="{gridCell} {column.align === 'right' ? 'text-right' : ''}"
				class:bg-[var(--ds-selection)]={isSelected}
				class:first:shadow-[inset_2px_0_0_var(--primary)]={isSelected}
			>
				{#if column.id === 'star'}
					<button
						type="button"
						class={starBtn}
						aria-pressed={row.starred}
						aria-label={row.starred ? `Unstar #${row.number}` : `Star #${row.number}`}
						onclick={(event) => {
							event.stopPropagation();
							onStar?.(row);
						}}
					>
						{row.starred ? '★' : '☆'}
					</button>
				{:else if column.id === 'state'}
					<i
						class="block size-[7px] flex-none rounded-full {row.state === 'open'
							? 'bg-[var(--ds-success)]'
							: row.state === 'draft'
								? 'bg-[var(--ds-meta)]'
								: row.state === 'merged'
									? 'bg-[var(--ds-info)]'
									: 'bg-[var(--ds-danger)]'}"
						title={row.state}
					></i>
				{:else if column.id === 'title'}
					<div class="min-w-0">
						<div class="flex min-w-0 items-center gap-1">
							{#if row.unread}<span class="size-1.5 flex-none rounded-full bg-primary" title={row.unread}></span>{/if}
							<button
								type="button"
								class="min-w-0 truncate border-0 bg-transparent p-0 text-left font-medium text-foreground hover:underline {focusRing}"
								onclick={(event) => {
									event.stopPropagation();
									onSelect?.(row);
									onOpen?.(row);
								}}>{row.title}</button
							>
						</div>
						<div class="mt-1 font-mono text-[10px] leading-none text-muted-foreground">
							#{row.number}{#if row.unread}<span class="ml-1">· new since you read</span>{/if}
						</div>
					</div>
				{:else if column.id === 'repo'}
					<span class="block truncate font-mono text-[12px]" title={row.repo}>{row.repo}</span>
				{:else if column.id === 'author'}
					<span class="block truncate font-mono text-[12px]" title={row.author}>{row.author}</span>
				{:else if column.id === 'role'}
					<span class="block truncate text-[12px] text-muted-foreground" title={row.role}>{row.role}</span>
				{:else if column.id === 'review'}
					<span class="flex min-w-0 overflow-hidden" title={row.review.label}><Badge tone={row.review.tone}>{row.review.label}</Badge></span>
				{:else if column.id === 'checks'}
					{#if row.checks && row.checks.total}
						<Badge tone={checksTone(row)} title={row.checks.failed ? `${row.checks.failed} failing` : undefined}
							>{checksText(row)}</Badge
						>
					{:else}
						<span class="text-[12px] text-muted-foreground">no checks</span>
					{/if}
				{:else if column.id === 'size'}
					<span class="whitespace-nowrap font-mono text-[11px]"
						><span class="text-[var(--ds-success)]">+{row.add}</span>
						<span class="text-[var(--ds-danger)]">−{row.del}</span></span
					>
				{:else if column.id === 'age'}
					<span class="flex items-center gap-1 whitespace-nowrap">
						<span class="text-[12px] text-muted-foreground">{row.age}</span>
						{#if row.stale}<Badge tone="warn" title="Waiting longer than the lane's threshold">stale</Badge>{/if}
					</span>
				{:else if column.id === 'briefing'}
					<div class="relative flex items-center gap-1.5">
						<button
							type="button"
							class="max-w-full truncate border-0 bg-transparent px-0 text-left font-sans text-[12px] text-muted-foreground hover:text-foreground"
							aria-expanded={expanded === prKey(row)}
							title={briefingText(row)}
							onclick={(event) => {
								event.stopPropagation();
								onExpand?.(row);
							}}
						>
							{briefingText(row)}
						</button>
						{#if expanded === prKey(row) && row.briefing}
							<div
								class="absolute left-0 top-full z-20 w-[min(520px,90vw)] rounded-[var(--ds-radius)] border border-border bg-popover p-2.5"
								onclick={(event) => event.stopPropagation()}
								role="presentation"
							>
								{#if row.briefing.summary}
									<p class="m-0 mb-2 whitespace-pre-wrap font-sans text-[12px] leading-[1.5]">{row.briefing.summary}</p>
								{:else}
									<p class="m-0 mb-2 font-sans text-[12px] text-muted-foreground">{row.briefing.error ?? 'No briefing yet.'}</p>
								{/if}
								{#if row.briefing.systems?.length}
									<div class="mb-2 flex flex-wrap gap-1">
										{#each row.briefing.systems as system (system)}<span
												class="rounded-[var(--ds-radius)] border border-border px-1.5 font-sans text-[11px]">{system}</span
											>{/each}
									</div>
								{/if}
								{#if row.briefing.priorities?.length}
									<ul class="m-0 mb-2 list-disc pl-4 font-sans text-[12px] text-muted-foreground">
										{#each row.briefing.priorities as priority (priority)}<li>{priority}</li>{/each}
									</ul>
								{/if}
							</div>
						{/if}
					</div>
				{:else if column.id === 'actions'}
					<div class={rowActions}>
						<button
							type="button"
							class={link}
							onclick={(event) => {
								event.stopPropagation();
								onOpen?.(row);
							}}>Open</button
						>
						<button
							type="button"
							class={link}
							aria-haspopup="menu"
							onclick={(event) => {
								event.stopPropagation();
								onSnooze?.(row, event.currentTarget);
							}}>Snooze…</button
						>
						<button
							type="button"
							class={link}
							onclick={(event) => {
								event.stopPropagation();
								onMute?.(row);
							}}>Mute</button
						>
						{#if rowActionsSnippet}{@render rowActionsSnippet(row)}{/if}
					</div>
				{:else}
					<span class={toneText('muted')}>{column.id}</span>
				{/if}
			</td>
		{/each}
	</tr>
{/snippet}
