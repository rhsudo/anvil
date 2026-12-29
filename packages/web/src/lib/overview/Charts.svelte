<script lang="ts">
	// The charts: Throughput beside Breakdown, then Pulse, then Speed, then the Burnup. The choices and what each draws are
	// overview-page/charts.svelte.ts's.
	import { BarChart, Donut, Heatmap, LineChart, PaneTitle, SegmentedControl, Sparkline, StatTile } from '@anvil/design-system';
	import { short } from '../duration.ts';
	import { BY, PER, RANGE, type Charts } from '../overview-page/charts.svelte.ts';

	let { charts }: { charts: Charts } = $props();

	const card = 'flex min-w-0 flex-col overflow-hidden rounded-lg border border-[var(--ds-line)] bg-card';
</script>

<div class="flex flex-col gap-3">
	<div class="grid gap-3 lg:grid-cols-[2fr_1fr]">
		<section class={card} aria-label="Throughput">
			<PaneTitle title="Throughput" />
			<div class="flex flex-col gap-1 p-3">
				<div class="flex justify-end">
					<SegmentedControl
						label="Throughput per"
						bind:value={charts.per}
						items={PER}
					/>
				</div>
				<BarChart label="Issues created and closed, and PRs merged, per {charts.per}" {...charts.throughput} />
				<p class="m-0 font-sans text-[11px] text-muted-foreground">Merged counts Local and goal PRs.</p>
			</div>
		</section>
		<section class={card} aria-label="Breakdown">
			<PaneTitle title="Breakdown" />
			<div class="flex min-h-0 flex-1 flex-col gap-1 p-3">
				<div class="flex justify-end">
					<SegmentedControl
						label="Breakdown by"
						bind:value={charts.by}
						items={BY}
					/>
				</div>
				<Donut label="Open issues by {charts.by}" slices={charts.slices} />
			</div>
		</section>
	</div>
	<section class={card} aria-label="Pulse">
		<PaneTitle title="Pulse" />
		<div class="p-3">
			<Heatmap label="Recorded events per day" {...charts.pulse} />
		</div>
	</section>
	<section aria-label="Speed" class="grid gap-3 md:grid-cols-3">
		{#each charts.speeds as { id, label, s } (id)}
			<div class="flex flex-col gap-2 rounded-lg border border-[var(--ds-line)] bg-card p-1">
				<StatTile {label} value={s?.count ? short(Number(s.medianMs)) : '–'} detail="Median of {s?.count ?? 0} in 30 days" />
				<div class="px-3 pb-2">
					<Sparkline label="{label}, daily median" values={(s?.points ?? []).map(Number)} format={(v: number) => short(v)} />
				</div>
			</div>
		{/each}
	</section>
	<section class={card} aria-label="Burnup">
		<PaneTitle title="Burnup" />
		<div class="flex flex-col gap-1 p-3">
			<div class="flex justify-end">
				<SegmentedControl
					label="Burnup range"
					bind:value={charts.range}
					items={RANGE}
				/>
			</div>
			<LineChart label="Open work: scope and done per day" {...charts.burnup} />
		</div>
	</section>
</div>
