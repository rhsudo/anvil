<script lang="ts">
	// Lines per category on one scale (one axis), a legend, and the data as a table for screen readers. The geometry is
	// charts.ts's; the hues follow the series order, as the bar chart's do. A series may end before the last category;
	// `mark` draws a dashed line at one, named in the legend and the table.
	import { LINE_STROKE, SERIES_BG, SERIES_STROKE, chartTable, foldSeries, lineChart } from '../charts.ts';
	import type { ChartMark, ChartSeries } from '../types.ts';

	let { label, categories, series: given, mark }: { label: string; categories: string[]; series: ChartSeries[]; mark?: ChartMark } = $props();

	const W = 600;
	const H = 160;
	// Series past the palette fold into "Other", so every line has a hue.
	const series = $derived(foldSeries(given));
	const g = $derived(lineChart(categories, series, W, H, mark?.index));
	const table = $derived(chartTable(categories, series, mark));
</script>

<figure class="flex min-w-0 flex-col gap-2">
	<svg viewBox="0 0 {W} {H}" class="h-auto w-full overflow-visible" role="img" aria-label={label}>
		<line x1="0" y1={H} x2={W} y2={H} class="stroke-border" stroke-width="1" />
		{#each g.lines as points, i (i)}
			{#if points}
				<polyline {points} fill="none" class={SERIES_STROKE[i]} stroke-width="2" stroke-linejoin="round" stroke-linecap="round" />
			{/if}
		{/each}
		{#if g.markX !== undefined}
			<line x1={g.markX} y1="0" x2={g.markX} y2={H} class={LINE_STROKE} stroke-width="1.5" stroke-dasharray="4 4" data-testid="chart-mark" />
		{/if}
	</svg>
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
	<table class="sr-only">
		<caption>{label}</caption>
		<thead><tr>{#each table.head as h, i (i)}<th scope="col">{h}</th>{/each}</tr></thead>
		<tbody>
			{#each table.rows as row, i (i)}
				<tr>{#each row as cell, j (j)}{#if j === 0}<th scope="row">{cell}</th>{:else}<td>{cell}</td>{/if}{/each}</tr>
			{/each}
		</tbody>
	</table>
</figure>
