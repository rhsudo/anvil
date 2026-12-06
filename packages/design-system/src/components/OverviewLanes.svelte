<script lang="ts">
	// The overview: five lanes, each a band and its rows. A lane that needs you opens the queue filtered to it.
	import { focusRing, grid, gridCell, gridWrap, link } from '../classes.ts';
	import Badge from './Badge.svelte';
	import Button from './Button.svelte';
	import { prKey } from '../pr.ts';
	import type { LaneData, PullRequestData } from '../types.ts';

	let {
		lanes,
		waiting,
		waitingOpen = true,
		onToggleWaiting,
		onOpen,
		onQueue,
		onSnooze,
		onMerge,
		summary,
		footnote,
		allClear = false
	}: {
		lanes: LaneData[];
		/** The waiting lane is folded under the actionable ones, collapsed by default on request. */
		waiting?: LaneData;
		waitingOpen?: boolean;
		onToggleWaiting?: () => void;
		onOpen?: (row: PullRequestData) => void;
		onQueue?: (laneId: string) => void;
		onSnooze?: (row: PullRequestData, anchor: HTMLElement) => void;
		onMerge?: (row: PullRequestData) => void;
		summary?: string;
		/** The line under the lanes, e.g. how many PRs have not been checked yet. */
		footnote?: string;
		allClear?: boolean;
	} = $props();

	// The overview is a summary: a lane shows its first rows, and the queue holds the rest.
	const LANE_ROWS = 8;
</script>

<div class="grid min-h-0 grid-rows-[auto_minmax(0,1fr)]">
	{#if summary}
		<div class="flex items-center gap-2 px-3 py-1.5 font-sans text-[12px] text-muted-foreground">{summary}</div>
	{/if}
	<div class={gridWrap}>
		<table class="{grid} table-fixed">
			<colgroup>
				{#each ['22px', 'auto', '170px', '112px', '56px', '90px', '100px', '150px'] as width, index (index)}<col style:width />{/each}
			</colgroup>
			<tbody>
				{#each lanes as lane, index (lane.id)}
					{#if index > 0}<tr aria-hidden="true"><td colspan="8" class="h-3"></td></tr>{/if}
					<tr class="border-y border-border bg-[var(--ds-panel)]">
						<td colspan="8" class="h-8 border-y border-border px-2.5 font-mono text-[10px] font-medium uppercase leading-none tracking-[.07em] text-foreground">
							<span class="flex items-center gap-2">
								<span>{lane.label}</span>
								<span class="text-muted-foreground">{lane.prs.length || lane.empty}</span>
								<span class="flex-1"></span>
								{#if lane.prs.length}
									<button
										type="button"
										class="font-sans text-[12px] normal-case tracking-normal text-muted-foreground hover:text-foreground"
										onclick={() => onQueue?.(lane.id)}>Open in queue</button
									>
								{/if}
							</span>
						</td>
					</tr>
					{#each lane.prs.slice(0, LANE_ROWS) as row (prKey(row))}
						{@render laneRow(row, false)}
					{/each}
					{#if lane.prs.length > LANE_ROWS}
						<tr>
							<td colspan="8" class="{gridCell} font-sans text-[12px] text-muted-foreground">
								+{lane.prs.length - LANE_ROWS} more ·
								<button type="button" class={link} onclick={() => onQueue?.(lane.id)}>Open in queue</button>
							</td>
						</tr>
					{/if}
				{/each}
				{#if waiting && waiting.prs.length}
					<tr aria-hidden="true"><td colspan="8" class="h-3"></td></tr>
					<tr class="border-y border-border bg-[var(--ds-panel)]">
						<td colspan="8" class="h-8 border-y border-border px-2.5">
							<button
								type="button"
								class="flex items-center gap-2 border-0 bg-transparent p-0 font-mono text-[10px] font-medium uppercase leading-none tracking-[.07em] text-foreground {focusRing}"
								aria-expanded={waitingOpen}
								onclick={() => onToggleWaiting?.()}
							>
								{waitingOpen ? '▾' : '▸'} {waiting.label} · {waiting.prs.length}
							</button>
						</td>
					</tr>
					{#if waitingOpen}
						{#each waiting.prs as row (prKey(row))}
							{@render laneRow(row, true)}
						{/each}
					{/if}
				{/if}
				{#if footnote || allClear}
					<tr>
						<td colspan="8" class="px-2 py-2.5">
							{#if footnote}<span class="font-sans text-[12px] text-muted-foreground">{footnote}</span>{/if}
							{#if allClear}
								<span class="ml-2 font-sans text-[12px] text-[var(--ds-success)]" role="status">All clear. Nothing needs you right now.</span>
							{/if}
						</td>
					</tr>
				{/if}
			</tbody>
		</table>
	</div>
</div>

{#snippet laneRow(row: PullRequestData, inWaiting: boolean)}
	<tr class="group cursor-default" data-row="on" ondblclick={() => onOpen?.(row)}>
		<td class={gridCell}>
			<i
				class="block size-[7px] rounded-full {row.state === 'open'
					? 'bg-[var(--ds-success)]'
					: row.state === 'draft'
						? 'bg-[var(--ds-meta)]'
						: row.state === 'merged'
							? 'bg-[var(--ds-info)]'
							: 'bg-[var(--ds-danger)]'}"
			></i>
		</td>
		<td class="{gridCell} min-w-[220px]">
			<div class="flex min-w-0 items-center gap-1">
				{#if row.unread}<span class="size-1.5 flex-none rounded-full bg-primary" title={row.unread}></span>{/if}
				<button
					type="button"
					class="min-w-0 truncate border-0 bg-transparent p-0 text-left font-medium text-foreground hover:underline"
					onclick={() => onOpen?.(row)}>{row.title}</button
				>
			</div>
			<div class="mt-1 font-mono text-[10px] leading-none text-muted-foreground">
				#{row.number}{#if row.unread}<span class="ml-1">· new since you read</span>{/if}
			</div>
		</td>
		<td class="{gridCell} whitespace-nowrap">{#if row.laneLabel}<Badge tone={row.laneTone ?? 'muted'}>{row.laneLabel}</Badge>{/if}</td>
		<td class="{gridCell} font-mono text-[12px]">{row.repo}</td>
		<td class="{gridCell} font-mono text-[12px]">#{row.number}</td>
		<td class="{gridCell} font-mono text-[12px]">{row.author}</td>
		<td class={gridCell}>
			<span class="whitespace-nowrap font-sans text-[12px] text-muted-foreground">{row.age}</span>
			{#if row.stale}
				<Badge tone="warn">stale</Badge>
			{/if}
		</td>
		<td class="{gridCell} text-right">
			<div class="flex justify-end gap-0.5 opacity-0 transition-opacity duration-[var(--ds-motion)] group-hover:opacity-100 group-focus-within:opacity-100">
				{#if row.canMerge}<Button variant="primary" onclick={() => onMerge?.(row)}>Merge</Button>{/if}
				{#if !inWaiting}
					<button
						type="button"
						class={link}
						aria-haspopup="menu"
						onclick={(event) => onSnooze?.(row, event.currentTarget)}>Snooze…</button
					>
				{/if}
			</div>
		</td>
	</tr>
{/snippet}
