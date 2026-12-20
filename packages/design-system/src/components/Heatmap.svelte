<script lang="ts">
	// A count per day as a week grid (columns are weeks, rows Monday first), with the total, the active days and a
	// Less–More scale; the summary is its text alternative. The geometry is charts.ts's.
	import { HEAT_BG, HEAT_CLASS, heatmapCells, heatmapMonths, heatmapSummary } from '../charts.ts';

	let {
		label,
		days,
		firstWeekday,
		total,
		activeDays,
		dayLabel = (i: number) => `day ${i + 1}`,
		monthOf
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
	const tip = (value: number, index: number) =>
		`${value === 0 ? 'No' : value} ${value === 1 ? 'event' : 'events'} on ${dayLabel(index)}`;
	const busiest = $derived.by(() => {
		const max = Math.max(0, ...days);
		return max > 0 ? { label: dayLabel(days.indexOf(max)), count: max } : undefined;
	});
	const summary = $derived(heatmapSummary(total, activeDays, busiest));

	// The hovered day's box: WebKit in the app shows no native tooltip, so the figure draws its own.
	let figure: HTMLElement | undefined = $state();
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
		hover = { text: tip(days[index] ?? 0, index), x: r.left + r.width / 2 - box.left, y: r.top - box.top };
	}
</script>

<figure class="relative flex min-w-0 flex-col gap-2" bind:this={figure}>
	<svg
		viewBox="0 0 {LEFT + Math.max(1, grid.weeks) * STEP} {TOP + 7 * STEP}"
		class="h-auto w-full"
		role="img"
		aria-label="{label}: {summary}"
		onpointermove={track}
		onpointerleave={() => (hover = undefined)}
	>
		{#each months as m (m.col)}
			<text x={LEFT + m.col * STEP} y="8" class="fill-muted-foreground text-[8px]">{m.label}</text>
		{/each}
		{#each WEEKDAYS as d (d.row)}
			<text x="0" y={TOP + d.row * STEP + 8} class="fill-muted-foreground text-[8px]">{d.label}</text>
		{/each}
		{#each grid.cells as c (c.index)}
			<rect
				x={LEFT + c.col * STEP}
				y={TOP + c.row * STEP}
				width={CELL}
				height={CELL}
				rx="2"
				class={HEAT_CLASS[c.level]}
				data-testid="heat-cell"
				data-index={c.index}
			/>
		{/each}
	</svg>
	{#if hover}
		<div
			class="pointer-events-none absolute z-10 -translate-x-1/2 -translate-y-full rounded-[var(--ds-radius)] border border-border bg-popover px-2 py-1 font-sans text-[12px] whitespace-nowrap text-foreground"
			style="left: {hover.x}px; top: {hover.y - 4}px"
			role="tooltip"
			data-testid="heat-tip"
		>
			{hover.text}
		</div>
	{/if}
	<div class="flex flex-wrap items-center justify-between gap-2 text-[12px] text-muted-foreground" aria-hidden="true">
		<span class="tabular-nums">{summary}</span>
		<span class="flex items-center gap-1">
			Less
			{#each HEAT_BG as bg (bg)}<i class="size-2.5 rounded-[2px] {bg}"></i>{/each}
			More
		</span>
	</div>
</figure>
