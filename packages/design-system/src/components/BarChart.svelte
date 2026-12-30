<script lang="ts">
	// Bars per category, with an optional line over them on the same scale (one axis), a legend, and the data as a
	// table for screen readers. The geometry is charts.ts's.
	import { LINE_BG, LINE_STROKE, SERIES_BG, SERIES_FILL, axisTicks, bandAt, barChart, chartTable, chartWords, foldSeries, softNames } from '../charts.ts';
	import type { ChartSeries, ChartSoft } from '../types.ts';
	import ChartChooser from './ChartChooser.svelte';
	import ChartTip from './ChartTip.svelte';

	let {
		label,
		categories,
		bars: given,
		line,
		soft,
		chosen,
		onchoose
	}: {
		label: string;
		categories: string[];
		bars: ChartSeries[];
		line?: ChartSeries;
		soft?: ChartSoft;
		/** The chosen point; with `onchoose`, a tap or the arrow keys choose one, and the page shows its numbers. */
		chosen?: number;
		onchoose?: (index: number) => void;
	} = $props();

	const W = 600;
	const H = 160;
	// Series past the palette fold into "Other", so every bar has a hue.
	const bars = $derived(foldSeries(given));
	const g = $derived(barChart(categories, bars, line, W, H));
	const all = $derived(line ? [...bars, line] : bars);
	const names = $derived(softNames(categories, soft));
	const table = $derived(chartTable(names, all));
	const picked = $derived(chosen !== undefined && chosen < categories.length ? chosen : undefined);

	// The hovered category's box: its name and every series' value, the line's included.
	let figure: HTMLElement | undefined = $state();
	let figureWidth = $state(0);
	let hover = $state<{ text: string; x: number; y: number } | undefined>();
	function track(e: PointerEvent) {
		const band = e.target instanceof Element ? e.target.closest('[data-index]') : null;
		const c = Number(band?.getAttribute('data-index'));
		if (!figure || !band || !Number.isInteger(c)) {
			hover = undefined;
			return;
		}
		const r = band.getBoundingClientRect();
		const box = figure.getBoundingClientRect();
		const values = [...bars, ...(line ? [line] : [])].map((s) => `${s.label} ${s.values[c] ?? 0}`);
		hover = { text: [names[c], ...values].join(' · '), x: r.left + r.width / 2 - box.left, y: r.top - box.top };
	}
</script>

<figure class="relative flex min-w-0 flex-col gap-2" bind:this={figure} bind:clientWidth={figureWidth}>
	<div class="relative">
	<svg
		viewBox="0 0 {W} {H}"
		class="block h-auto w-full overflow-visible"
		role="img"
		aria-label={label}
		onpointermove={track}
		onpointerleave={() => (hover = undefined)}
	>
		<line x1="0" y1={H} x2={W} y2={H} class="stroke-border" stroke-width="1" />
		{#if picked !== undefined}<rect x={(picked * W) / categories.length} y="0" width={W / categories.length} height={H} class="fill-muted" data-testid="chart-chosen" />{/if}
		{#each g.rects as r (`${r.category}:${r.series}`)}
			{#if r.h > 0}<rect x={r.x} y={r.y} width={r.w} height={r.h} rx="2" class="{SERIES_FILL[r.series]} {soft && r.category >= soft.from ? 'opacity-40' : ''}" />{/if}
		{/each}
		<!-- A transparent band per category, over the bars and under nothing, catches the hover anywhere in its column. -->
		{#each categories as category, c (c)}
			<rect x={(c * W) / categories.length} y="0" width={W / categories.length} height={H} class="fill-transparent" data-index={c} data-category={category} data-testid="bar-band" />
		{/each}
		{#if line && g.points.length}
			<polyline points={g.line} fill="none" class="pointer-events-none {LINE_STROKE}" stroke-width="2" stroke-linejoin="round" />
			{#each g.points as p, i (i)}
				<circle cx={p.x} cy={p.y} r="4" class="pointer-events-none fill-foreground stroke-card" stroke-width="2" />
			{/each}
		{/if}
	</svg>
	{#if onchoose}<ChartChooser {label} count={categories.length} chosen={picked} words={picked === undefined ? undefined : chartWords(names, all, picked)} at={(x: number) => bandAt(categories.length, x)} {onchoose} />{/if}
	</div>
	{#if hover}<ChartTip text={hover.text} x={hover.x} y={hover.y} width={figureWidth} />{/if}
	{#if categories.length}
		<!-- The x axis: a tick and its name under every `every`-th category, at most about 7, the last always shown. -->
		<div class="relative h-5 text-[11px] text-muted-foreground tabular-nums" aria-hidden="true" data-testid="x-axis">
			{#each axisTicks(categories.length) as c (c)}
				<span class="absolute top-0 flex -translate-x-1/2 flex-col items-center whitespace-nowrap" style="left: {((c + 0.5) / categories.length) * 100}%">
					<i class="h-1 w-px bg-border"></i>{categories[c]}
				</span>
			{/each}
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
