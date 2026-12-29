<script lang="ts">
	// Lines per category on one scale (one axis), a legend, and the data as a table for screen readers. The geometry is
	// charts.ts's; the hues follow the series order, as the bar chart's do. A series may end before the last category;
	// `mark` draws a dashed line at one, named in the legend and the table.
	import { LINE_STROKE, SERIES_BG, SERIES_STROKE, chartTable, chartWords, foldSeries, lineChart, pointAt } from '../charts.ts';
	import type { ChartMark, ChartSeries } from '../types.ts';
	import ChartChooser from './ChartChooser.svelte';

	let {
		label,
		categories,
		series: given,
		mark,
		chosen,
		onchoose
	}: {
		label: string;
		categories: string[];
		series: ChartSeries[];
		mark?: ChartMark;
		/** The chosen point; with `onchoose`, a tap or the arrow keys choose one, and the page shows its numbers. */
		chosen?: number;
		onchoose?: (index: number) => void;
	} = $props();

	const W = 600;
	const H = 160;
	// Series past the palette fold into "Other", so every line has a hue.
	const series = $derived(foldSeries(given));
	const g = $derived(lineChart(categories, series, W, H, mark?.index));
	const table = $derived(chartTable(categories, series, mark));
	const picked = $derived(chosen !== undefined && chosen < categories.length ? chosen : undefined);
	const pickedX = $derived(picked === undefined ? undefined : categories.length > 1 ? (picked * W) / (categories.length - 1) : W / 2);
</script>

<figure class="flex min-w-0 flex-col gap-2">
	<div class="relative">
	<svg viewBox="0 0 {W} {H}" class="block h-auto w-full overflow-visible" role="img" aria-label={label}>
		<line x1="0" y1={H} x2={W} y2={H} class="stroke-border" stroke-width="1" />
		{#if pickedX !== undefined}<line x1={pickedX} y1="0" x2={pickedX} y2={H} class="stroke-muted-foreground" stroke-width="3" data-testid="chart-chosen" />{/if}
		{#each g.lines as points, i (i)}
			{#if points}
				<polyline {points} fill="none" class={SERIES_STROKE[i]} stroke-width="2" stroke-linejoin="round" stroke-linecap="round" />
			{/if}
		{/each}
		{#if g.markX !== undefined}
			<line x1={g.markX} y1="0" x2={g.markX} y2={H} class={LINE_STROKE} stroke-width="1.5" stroke-dasharray="4 4" data-testid="chart-mark" />
		{/if}
	</svg>
	{#if onchoose}<ChartChooser {label} count={categories.length} chosen={picked} words={picked === undefined ? undefined : chartWords(categories, series, picked, mark)} at={(x: number) => pointAt(categories.length, x)} {onchoose} />{/if}
	</div>
	{#if categories.length}
		<div class="flex justify-between text-[11px] text-muted-foreground tabular-nums" aria-hidden="true">
			<span>{categories[0]}</span>
			{#if categories.length > 1}<span>{categories[categories.length - 1]}</span>{/if}
		</div>
	{/if}
	{#if series.length > 1 || mark}
		<ul class="flex flex-wrap gap-x-4 gap-y-1 text-[12px] text-muted-foreground" aria-hidden="true">
			{#each series as s, i (i)}
				<li class="flex items-center gap-1.5"><i class="h-0.5 w-3 rounded-full {SERIES_BG[i]}"></i>{s.label}</li>
			{/each}
			{#if mark}<li class="flex items-center gap-1.5"><i class="h-3 border-l-2 border-dashed border-foreground"></i>{mark.label}</li>{/if}
		</ul>
	{/if}
	{#if !onchoose}<table class="sr-only">
		<caption>{label}</caption>
		<thead><tr>{#each table.head as h, i (i)}<th scope="col">{h}</th>{/each}</tr></thead>
		<tbody>
			{#each table.rows as row, i (i)}
				<tr>{#each row as cell, j (j)}{#if j === 0}<th scope="row">{cell}</th>{:else}<td>{cell}</td>{/if}{/each}</tr>
			{/each}
		</tbody>
	</table>{/if}
</figure>
