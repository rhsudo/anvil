<script lang="ts">
	// The charts: Throughput beside Breakdown, then Pulse, then Speed, then the Burnup. The choices and what each draws are
	// overview-page/charts.svelte.ts's.
	import { BarChart, Donut, Heatmap, LineChart, PaneTitle, SegmentedControl, Sparkline, StatTile } from '@anvil/design-system';
	import { short } from '../duration.ts';
	import { BY, PER, RANGE, type Charts } from '../overview-page/charts.svelte.ts';
	import { subjectHref, workWords } from '../overview-page/words.ts';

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
	<section class={card} aria-label="Held up after merge">
		<PaneTitle title="Held up after merge" />
		<div class="flex flex-col gap-1 p-3 font-sans text-[12.5px]">
			{#if charts.heldUp.categories.length}
				<BarChart label="Work merged per week, and what needed a fix later" {...charts.heldUp} chosen={charts.week?.at} onchoose={charts.chooseWeek} />
				<p class="m-0 {charts.week ? '' : 'text-muted-foreground'}" aria-live="polite" data-testid="chart-words">{charts.week?.words ?? 'Choose a week to list its work.'}</p>
				{#if charts.week}
					<ul class="m-0 max-h-[220px] list-none overflow-y-auto p-0">
						{#each charts.week.work as w (w.subjectId)}
							<li data-testid="held-up-work">
								<!-- eslint-disable-next-line svelte/no-navigation-without-resolve -- subjectHref() resolves the route -->
								<a class="flex h-8 min-w-0 items-center gap-2 hover:bg-muted" href={subjectHref(w)}><span class="min-w-0 flex-1 truncate">{w.title}</span><span class="flex-none text-muted-foreground">{workWords(w)}</span></a>
							</li>
						{:else}
							<li class="text-muted-foreground">Nothing merged that week.</li>
						{/each}
					</ul>
				{/if}
			{/if}
			<p class="m-0 text-[11px] text-muted-foreground">{charts.heldUpNote}</p>
		</div>
	</section>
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
