<script lang="ts">
	// A chart on a phone: its name and choices, the chart, the chosen point's numbers under it, and all of them in a table.
	import type { Snippet } from 'svelte';
	import { card } from './classes.ts';

	let {
		title,
		words,
		hint = 'Tap the chart for its numbers.',
		table,
		choices,
		detail,
		children
	}: {
		title: string;
		/** The chosen point's numbers; without one, the hint. */
		words?: string;
		hint?: string;
		table: { head: string[]; rows: string[][] };
		choices?: Snippet;
		/** More about the chosen point, under its numbers. */
		detail?: Snippet;
		children: Snippet;
	} = $props();

	let open = $state(false);
	const cell = 'border-b border-border px-2 py-2 text-left font-normal tabular-nums [overflow-wrap:anywhere]';
</script>

<section class="{card()} flex min-w-0 flex-col gap-3" aria-label={title}>
	<h2 class="font-[650]">{title}</h2>
	{@render choices?.()}
	{@render children()}
	{#if table.rows.length}
		<p class="text-[14px] {words ? 'text-foreground' : 'text-muted-foreground'}" aria-live="polite" data-testid="chart-words">{words ?? hint}</p>
		{@render detail?.()}
		<details bind:open>
			<summary class="flex min-h-11 touch-manipulation items-center text-[14px] text-muted-foreground">{open ? 'Hide the numbers' : 'Show the numbers'}</summary>
			{#if open}
				<div class="max-h-[60vh] overflow-auto">
					<table class="w-full border-collapse text-[14px]" aria-label="{title}: every number">
						<thead><tr>{#each table.head as h, i (i)}<th scope="col" class="{cell} text-muted-foreground">{h}</th>{/each}</tr></thead>
						<tbody>
							{#each table.rows as row, i (i)}
								<tr>{#each row as value, j (j)}{#if j === 0}<th scope="row" class={cell}>{value}</th>{:else}<td class={cell}>{value}</td>{/if}{/each}</tr>
							{/each}
						</tbody>
					</table>
				</div>
			{/if}
		</details>
	{:else}
		<p class="text-[14px] text-muted-foreground">Nothing to show yet.</p>
	{/if}
</section>
