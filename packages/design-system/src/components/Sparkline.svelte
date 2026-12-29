<script lang="ts">
	// A small trend line; its summary (first, last, highest, in the caller's format) is its text alternative. The
	// geometry is charts.ts's.
	import { SERIES_BG, SERIES_STROKE, pointAt, sparklinePoints, sparklineSummary } from '../charts.ts';

	import ChartChooser from './ChartChooser.svelte';

	let {
		label,
		values,
		format = (v: number) => String(v),
		pointLabel = (i: number) => `point ${i + 1}`,
		chosen,
		onchoose
	}: {
		label: string;
		values: number[];
		format?: (v: number) => string;
		/** A point's name, by its index. */
		pointLabel?: (index: number) => string;
		/** The chosen point; with `onchoose`, a tap or the arrow keys choose one, and the page shows its numbers. */
		chosen?: number;
		onchoose?: (index: number) => void;
	} = $props();

	const W = 120;
	const H = 28;
	const points = $derived(sparklinePoints(values, W, H));
	const picked = $derived(chosen !== undefined && chosen < values.length ? chosen : undefined);
	/** Where the chosen point is, in the drawing's percent: the drawing is stretched, and a dot in it would be too. */
	const dot = $derived.by(() => {
		const [x, y] = picked === undefined ? [] : (points.split(' ')[picked] ?? '').split(',').map(Number);
		return x === undefined || y === undefined ? undefined : { x: values.length > 1 ? (x / W) * 100 : 50, y: (y / H) * 100 };
	});
</script>

{#snippet drawing()}
<svg
	viewBox="0 0 {W} {H}"
	class="h-7 w-full overflow-visible"
	preserveAspectRatio="none"
	role="img"
	aria-label="{label}: {sparklineSummary(values, format)}"
>
	{#if points}
		<polyline
			{points}
			fill="none"
			class={SERIES_STROKE[0]}
			stroke-width="2"
			stroke-linejoin="round"
			vector-effect="non-scaling-stroke"
		/>
	{/if}
</svg>
{/snippet}

{#if onchoose}
	<!-- Taller than its line: a finger needs 44 px. -->
	<div class="relative py-2">
		<div class="relative">
			{@render drawing()}
			{#if dot}<i class="absolute size-2.5 -translate-1/2 rounded-full {SERIES_BG[0]}" style="left: {dot.x}%; top: {dot.y}%" data-testid="chart-chosen"></i>{/if}
		</div>
		<ChartChooser {label} count={values.length} chosen={picked} words={picked === undefined ? undefined : `${pointLabel(picked)} · ${format(values[picked])}`} at={(x: number) => pointAt(values.length, x)} {onchoose} />
	</div>
{:else}{@render drawing()}{/if}
