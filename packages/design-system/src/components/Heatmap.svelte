<script lang="ts">
	// A count per day as a week grid (columns are weeks, rows Monday first), with the total, the active days and a
	// Less–More scale; the summary is its text alternative. The geometry is charts.ts's.
	import { HEAT_BG, HEAT_CLASS, dayAt, dayWords, heatmapCells, heatmapMonths, heatmapSummary } from '../charts.ts';
	import ChartChooser from './ChartChooser.svelte';
	import ChartTip from './ChartTip.svelte';

	let {
		label,
		days,
		firstWeekday,
		total,
		activeDays,
		dayLabel = (i: number) => `day ${i + 1}`,
		monthOf,
		wrap = Infinity,
		chosen,
		onchoose
	}: {
		label: string;
		/** A count per day, oldest first. */
		days: number[];
		/** The first day's `Date.getDay()` (0 Sunday). */
		firstWeekday: number;
		total: number;
		activeDays: number;
		/** A day's name for the summary and its cell's tooltip, by its index. */
		dayLabel?: (index: number) => string;
		/** A day's month name, by its index: the column labels; none without it. */
		monthOf?: (index: number) => string;
		/** How many weeks fit side by side: the rest go on below, for a narrow screen. */
		wrap?: number;
		/** The chosen day; with `onchoose`, a tap or the arrow keys choose one, and the page shows its numbers. */
		chosen?: number;
		onchoose?: (index: number) => void;
	} = $props();

	const CELL = 10;
	const STEP = 12;
	// Room for the weekday names at the left and the month names on top.
	const LEFT = 24;
	const TOP = $derived(monthOf ? 12 : 0);
	const WEEKDAYS = [
		{ row: 0, label: 'Mon' },
		{ row: 2, label: 'Wed' },
		{ row: 4, label: 'Fri' }
	];
	const grid = $derived(heatmapCells(days, firstWeekday));
	const months = $derived(monthOf ? heatmapMonths(grid.cells, monthOf) : []);
	const tip = (index: number) => dayWords(days[index] ?? 0, dayLabel(index));
	// The weeks in strips, one under the other.
	const across = $derived(Math.min(wrap, Math.max(1, grid.weeks)));
	const strips = $derived(Math.ceil(Math.max(1, grid.weeks) / across));
	const TALL = $derived(TOP + 7 * STEP);
	const x = (col: number) => LEFT + (col % across) * STEP;
	const top = (col: number) => Math.floor(col / across) * (TALL + STEP);
	const width = $derived(LEFT + across * STEP);
	const height = $derived(strips * TALL + (strips - 1) * STEP);
	const picked = $derived(chosen !== undefined && chosen < days.length ? chosen : undefined);
	function at(fx: number, fy: number) {
		const strip = Math.min(strips - 1, Math.floor((fy * height) / (TALL + STEP)));
		const col = Math.min(across - 1, Math.max(0, (fx * width - LEFT) / STEP));
		return dayAt(days.length, firstWeekday, strip * across + Math.floor(col), (fy * height - strip * (TALL + STEP) - TOP) / STEP);
	}
	const busiest = $derived.by(() => {
		const max = Math.max(0, ...days);
		return max > 0 ? { label: dayLabel(days.indexOf(max)), count: max } : undefined;
	});
	const summary = $derived(heatmapSummary(total, activeDays, busiest));

	// The hovered day's box: WebKit in the app shows no native tooltip, so the figure draws its own.
	let figure: HTMLElement | undefined = $state();
	let figureWidth = $state(0);
	let hover = $state<{ text: string; x: number; y: number } | undefined>();
	/** The day under the pointer, by its cell's `data-index`; anywhere else hides the box. */
	function track(e: PointerEvent) {
		const cell = e.target instanceof Element ? e.target.closest('[data-index]') : null;
		const index = Number(cell?.getAttribute('data-index'));
		if (!figure || !cell || !Number.isInteger(index)) {
			hover = undefined;
			return;
		}
		const r = cell.getBoundingClientRect();
		const box = figure.getBoundingClientRect();
		hover = { text: tip(index), x: r.left + r.width / 2 - box.left, y: r.top - box.top };
	}
</script>

<figure class="relative flex min-w-0 flex-col gap-2" bind:this={figure} bind:clientWidth={figureWidth}>
	<div class="relative">
	<svg
		viewBox="0 0 {width} {height}"
		class="block h-auto w-full"
		role="img"
		aria-label="{label}: {summary}"
		onpointermove={track}
		onpointerleave={() => (hover = undefined)}
	>
		{#each months as m (m.col)}
			<text x={x(m.col)} y={top(m.col) + 8} class="fill-muted-foreground text-[8px]">{m.label}</text>
		{/each}
		{#each Array(strips).keys() as strip (strip)}
			{#each WEEKDAYS as d (d.row)}
				<text x="0" y={strip * (TALL + STEP) + TOP + d.row * STEP + 8} class="fill-muted-foreground text-[8px]">{d.label}</text>
			{/each}
		{/each}
		{#each grid.cells as c (c.index)}
			<rect
				x={x(c.col)}
				y={top(c.col) + TOP + c.row * STEP}
				width={CELL}
				height={CELL}
				rx="2"
				class="{HEAT_CLASS[c.level]} {picked === c.index ? 'stroke-foreground' : ''}"
				stroke-width="2"
				data-testid="heat-cell"
				data-index={c.index}
			/>
		{/each}
	</svg>
	{#if onchoose}<ChartChooser {label} count={days.length} chosen={picked} words={picked === undefined ? undefined : tip(picked)} {at} {onchoose} />{/if}
	</div>
	{#if hover}<ChartTip text={hover.text} x={hover.x} y={hover.y} width={figureWidth} />{/if}
	<div class="flex flex-wrap items-center justify-between gap-2 text-[12px] text-muted-foreground" aria-hidden="true">
		<span class="tabular-nums">{summary}</span>
		<span class="flex items-center gap-1">
			Less
			{#each HEAT_BG as bg (bg)}<i class="size-2.5 rounded-[2px] {bg}"></i>{/each}
			More
		</span>
	</div>
</figure>
