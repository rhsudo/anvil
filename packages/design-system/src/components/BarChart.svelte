<script lang="ts">
	// Bars per category, with an optional line over them on the same scale (one axis), a legend, and the data as a
	// table for screen readers. The geometry is charts.ts's.
	import { LINE_BG, LINE_STROKE, SERIES_BG, SERIES_FILL, barChart, chartTable, foldSeries } from '../charts.ts';
	import type { ChartSeries } from '../types.ts';

	let {
		label,
		categories,
		bars: given,
		line
	}: { label: string; categories: string[]; bars: ChartSeries[]; line?: ChartSeries } = $props();

	const W = 600;
	const H = 160;
	// Series past the palette fold into "Other", so every bar has a hue.
	const bars = $derived(foldSeries(given));
	const g = $derived(barChart(categories, bars, line, W, H));
	const table = $derived(chartTable(categories, line ? [...bars, line] : bars));
</script>

<figure class="flex min-w-0 flex-col gap-2">
	<svg viewBox="0 0 {W} {H}" class="h-auto w-full overflow-visible" role="img" aria-label={label}>
		<line x1="0" y1={H} x2={W} y2={H} class="stroke-border" stroke-width="1" />
		{#each g.rects as r (`${r.category}:${r.series}`)}
			{#if r.h > 0}<rect x={r.x} y={r.y} width={r.w} height={r.h} rx="2" class={SERIES_FILL[r.series]} />{/if}
		{/each}
		{#if line && g.points.length}
			<polyline points={g.line} fill="none" class={LINE_STROKE} stroke-width="2" stroke-linejoin="round" />
			{#each g.points as p, i (i)}
				<circle cx={p.x} cy={p.y} r="4" class="fill-foreground stroke-card" stroke-width="2" />
			{/each}
		{/if}
	</svg>
	{#if categories.length}
		<div class="flex justify-between text-[11px] text-muted-foreground tabular-nums" aria-hidden="true">
			<span>{categories[0]}</span>
			{#if categories.length > 1}<span>{categories[categories.length - 1]}</span>{/if}
		</div>
	{/if}
	{#if bars.length + (line ? 1 : 0) > 1}
		<ul class="flex flex-wrap gap-x-4 gap-y-1 text-[12px] text-muted-foreground" aria-hidden="true">
			{#each bars as s, i (i)}
				<li class="flex items-center gap-1.5"><i class="size-2.5 rounded-[2px] {SERIES_BG[i]}"></i>{s.label}</li>
			{/each}
			{#if line}
				<li class="flex items-center gap-1.5"><i class="h-0.5 w-3 rounded-full {LINE_BG}"></i>{line.label}</li>
			{/if}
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
