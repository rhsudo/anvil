<script lang="ts" generics="Row extends OverviewRowData">
	// The overview: the lanes that need you, each a band and its rows, then Waiting folded under them. Every word comes
	// from the server; a lane that needs you opens the queue filtered to it.
	import { focusRing, grid, gridCell, gridWrap, link } from '../classes.ts';
	import { press } from '../press.ts';
	import Badge from './Badge.svelte';
	import type { Snippet } from 'svelte';
	import type { LaneData, OverviewRowData } from '../types.ts';

	let {
		lanes,
		waiting,
		waitingOpen = true,
		onToggleWaiting,
		onQueue,
		actions,
		limit = 5,
		summary,
		footnote,
		allClear = false
	}: {
		lanes: LaneData<Row>[];
		/** The waiting lane, folded under the actionable ones. */
		waiting?: LaneData<Row>;
		waitingOpen?: boolean;
		onToggleWaiting?: () => void;
		onQueue?: (laneId: string) => Promise<unknown>;
		/** A row's actions (Merge, Snooze), shown on hover or focus. */
		actions?: Snippet<[Row, LaneData<Row>]>;
		/** A lane shows its first rows; the queue holds the rest. */
		limit?: number;
		summary?: string;
		/** The line under the lanes, e.g. how many PRs have not been checked yet. */
		footnote?: string;
		/** Nothing needs you: the actionable lanes give way to one line. */
		allClear?: boolean;
	} = $props();

	let parkedOpen = $state<Record<string, boolean>>({});
	const band = 'h-8 border-y border-border bg-[var(--ds-panel)] px-2.5 text-left font-sans text-[12px] font-medium leading-none text-foreground';
	const words = 'font-sans text-[12px] font-normal normal-case tracking-normal text-muted-foreground';
	const COLS = 6;
</script>

<div class="flex min-h-0 flex-col">
	{#if summary}<p data-testid="briefing" class="px-3 py-1.5 font-sans text-[12px] text-muted-foreground">{summary}</p>{/if}
	<div class="{gridWrap} flex-1">
		<table class="{grid} table-fixed">
			<colgroup>
				{#each ['auto', '210px', '150px', '110px', '120px', '190px'] as width, index (index)}<col style:width />{/each}
			</colgroup>
			{#if allClear}
				<tbody>
					<tr>
						<td colspan={COLS} class="px-2.5 py-6 text-center font-sans text-[13px] text-muted-foreground"><p role="status">All clear. Nothing needs you right now.</p></td>
					</tr>
				</tbody>
			{:else}
				{#each lanes as lane (lane.id)}{@render laneBody(lane, true)}{/each}
			{/if}
			{#if waiting}{@render laneBody(waiting, waitingOpen, onToggleWaiting)}{/if}
			{#if footnote}
				<tbody>
					<tr><td colspan={COLS} class="px-2.5 py-2.5 font-sans text-[12px] text-muted-foreground">{footnote}</td></tr>
				</tbody>
			{/if}
		</table>
	</div>
</div>

{#snippet laneBody(lane: LaneData<Row>, open: boolean, toggle?: () => void)}
	<tbody id="lane-{lane.id}" data-testid="lane" data-lane={lane.id} aria-labelledby="lane-{lane.id}-heading" class="scroll-mt-2">
		<tr aria-hidden="true"><td colspan={COLS} class="h-3"></td></tr>
		<tr>
			<th colspan={COLS} scope="rowgroup" class={band}>
				<span class="flex items-center gap-2">
					<span id="lane-{lane.id}-heading" role="heading" aria-level="2">
						{#if toggle && lane.rows.length}
							<button type="button" class="border-0 bg-transparent p-0 {focusRing}" aria-expanded={open} onclick={toggle}>{open ? '▾' : '▸'} {lane.label}</button>
						{:else}{lane.label}{/if}
					</span>
					{#if lane.rows.length}
						<button
							type="button"
							class="text-muted-foreground hover:text-foreground {focusRing}"
							aria-label="{lane.label}: open all {lane.rows.length} in the queue"
							onclick={press(async () => onQueue?.(lane.id))}>{lane.rows.length}</button
						>
						{#if lane.summary}<span class={words}>{lane.summary}</span>{/if}
					{:else}
						<span class={words}>{lane.empty}</span>
					{/if}
				</span>
			</th>
		</tr>
		{#if open}
			{#each lane.rows.slice(0, limit) as row (row.key)}{@render laneRow(row, lane)}{/each}
			{#if lane.rows.length > limit}
				<tr>
					<td colspan={COLS} class={gridCell}>
						<button type="button" class={link} onclick={press(async () => onQueue?.(lane.id))}>Show all {lane.rows.length} →</button>
					</td>
				</tr>
			{/if}
			{#if lane.parked?.length}
				<tr>
					<td colspan={COLS} class={gridCell}>
						<button type="button" class={link} aria-expanded={parkedOpen[lane.id] ?? false} onclick={() => (parkedOpen[lane.id] = !parkedOpen[lane.id])}
							>{parkedOpen[lane.id] ? '▾' : '▸'} Parked ({lane.parked.length})</button
						>
					</td>
				</tr>
				{#if parkedOpen[lane.id]}
					{#each lane.parked as row (row.key)}{@render laneRow(row, lane)}{/each}
				{/if}
			{/if}
		{/if}
	</tbody>
{/snippet}

{#snippet laneRow(row: Row, lane: LaneData<Row>)}
	<tr class="group" data-testid="overview-row" data-url={row.url}>
		<td class={gridCell}>
			<a href={row.href} class="block truncate font-medium text-foreground hover:underline {focusRing}" aria-label={row.description || undefined}>{row.title}</a>
			<div class="mt-1 flex min-w-0 items-center gap-1.5 truncate font-mono text-[10px] leading-none text-muted-foreground">
				<span>#{row.number}</span>
				{#each row.notes ?? [] as note (note)}<span>· {note}</span>{/each}
				{#if row.link}<a href={row.link} target="_blank" rel="noreferrer" class="font-sans hover:text-foreground hover:underline">Open the failing job ↗</a>{/if}
			</div>
		</td>
		<td class={gridCell}>
			<span class="flex flex-wrap gap-1">
				{#each row.reasons as reason (reason.label)}<Badge tone={reason.tone}>{reason.label}</Badge>{/each}
			</span>
		</td>
		<td class="{gridCell} truncate font-mono text-[12px]">{row.repo}</td>
		<td class="{gridCell} truncate font-mono text-[12px]">{row.person ?? ''}</td>
		<td class={gridCell}>
			<span class="flex items-center gap-1.5 whitespace-nowrap font-sans text-[12px] text-muted-foreground" title={row.waitingTitle}>
				{row.waiting}
				{#if row.stale}<Badge tone="warn" title={row.stale.title}>{row.stale.label}</Badge>{/if}
			</span>
		</td>
		<td class="{gridCell} text-right">
			<div class="flex justify-end gap-0.5 opacity-0 transition-opacity duration-[var(--ds-motion)] group-hover:opacity-100 group-focus-within:opacity-100">
				{#if actions}{@render actions(row, lane)}{/if}
			</div>
		</td>
	</tr>
{/snippet}
