<script lang="ts">
	// Shares of a whole as a ring, its total in the middle, a legend with each word and count, and the data as a table
	// for screen readers. Slices past the palette fold into "Other". The geometry is charts.ts's.
	import { SERIES_BG, SERIES_FILL, donutArcs, donutSummary, foldSlices } from '../charts.ts';
	import type { ChartSlice } from '../types.ts';

	let { label, slices }: { label: string; slices: ChartSlice[] } = $props();

	const R = 60;
	const shown = $derived(foldSlices(slices));
	const arcs = $derived(donutArcs(shown, R, 40));
	const total = $derived(shown.reduce((n, s) => n + s.count, 0));
</script>

<figure class="flex min-h-0 min-w-0 flex-1 flex-wrap items-center justify-center gap-x-8 gap-y-4">
	<div class="relative size-44 flex-none">
		<svg viewBox="0 0 {2 * R} {2 * R}" class="size-full" role="img" aria-label="{label}: {donutSummary(shown)}">
			<circle cx={R} cy={R} r={R - 10} class="fill-none stroke-muted" stroke-width="20" />
			{#each arcs as a (a.slice)}
				<path d={a.path} fill-rule="evenodd" class="{SERIES_FILL[a.slice]} stroke-card" stroke-width="2" />
			{/each}
		</svg>
		<span
			class="absolute inset-0 grid place-items-center text-[24px] font-semibold text-foreground tabular-nums"
			aria-hidden="true">{total}</span
		>
	</div>
	<ul class="flex min-w-40 flex-col gap-1.5 text-[13px]" aria-hidden="true">
		{#each shown as s, i (i)}
			<li class="flex items-center gap-1.5">
				<i class="size-2.5 flex-none rounded-[2px] {SERIES_BG[i]}"></i>
				<span class="truncate text-muted-foreground">{s.label || 'None'}</span>
				<span class="ml-auto pl-2 text-foreground tabular-nums">{s.count}</span>
			</li>
		{/each}
	</ul>
	<table class="sr-only">
		<caption>{label}</caption>
		<thead><tr><th scope="col"></th><th scope="col">Count</th></tr></thead>
		<tbody>
			{#each shown as s, i (i)}<tr><th scope="row">{s.label || 'None'}</th><td>{s.count}</td></tr>{/each}
		</tbody>
	</table>
</figure>
