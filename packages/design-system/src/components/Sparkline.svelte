<script lang="ts">
	// A small trend line; its summary (first, last, highest, in the caller's format) is its text alternative. The
	// geometry is charts.ts's.
	import { SERIES_STROKE, sparklinePoints, sparklineSummary } from '../charts.ts';

	let {
		label,
		values,
		format = (v: number) => String(v)
	}: { label: string; values: number[]; format?: (v: number) => string } = $props();

	const W = 120;
	const H = 28;
	const points = $derived(sparklinePoints(values, W, H));
</script>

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
