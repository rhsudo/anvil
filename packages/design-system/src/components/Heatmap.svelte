<script lang="ts">
	// A count per day as a week grid (columns are weeks, rows Monday first), with the total, the active days and a
	// Less–More scale; the summary is its text alternative. The geometry is charts.ts's.
	import { HEAT_BG, HEAT_CLASS, heatmapCells, heatmapSummary } from '../charts.ts';

	let {
		label,
		days,
		firstWeekday,
		total,
		activeDays,
		dayLabel = (i: number) => `day ${i + 1}`
	}: {
		label: string;
		/** A count per day, oldest first. */
		days: number[];
		/** The first day's `Date.getDay()` (0 Sunday). */
		firstWeekday: number;
		total: number;
		activeDays: number;
		/** A day's name for the summary, by its index. */
		dayLabel?: (index: number) => string;
	} = $props();

	const CELL = 10;
	const STEP = 12;
	const grid = $derived(heatmapCells(days, firstWeekday));
	const busiest = $derived.by(() => {
		const max = Math.max(0, ...days);
		return max > 0 ? { label: dayLabel(days.indexOf(max)), count: max } : undefined;
	});
	const summary = $derived(heatmapSummary(total, activeDays, busiest));
</script>

<figure class="flex min-w-0 flex-col gap-2">
	<svg
		viewBox="0 0 {Math.max(1, grid.weeks) * STEP} {7 * STEP}"
		class="h-auto w-full"
		role="img"
		aria-label="{label}: {summary}"
	>
		{#each grid.cells as c (c.index)}
			<rect x={c.col * STEP} y={c.row * STEP} width={CELL} height={CELL} rx="2" class={HEAT_CLASS[c.level]} />
		{/each}
	</svg>
	<div class="flex flex-wrap items-center justify-between gap-2 text-[12px] text-muted-foreground" aria-hidden="true">
		<span class="tabular-nums">{summary}</span>
		<span class="flex items-center gap-1">
			Less
			{#each HEAT_BG as bg (bg)}<i class="size-2.5 rounded-[2px] {bg}"></i>{/each}
			More
		</span>
	</div>
</figure>
