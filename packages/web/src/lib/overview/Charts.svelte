<script lang="ts">
	// The charts: Throughput beside Breakdown, then Pulse, then Speed, then the Burnup. The server counted every number; these draw them.
	import { BarChart, Donut, Heatmap, LineChart, PaneTitle, SegmentedControl, Sparkline, StatTile } from '@anvil/design-system';
	import type { WatchStatsResponse } from '../../client/anvil/v1/overview_pb.ts';
	import { NO_MILESTONE } from '../board.ts';
	import { short } from '../duration.ts';
	import { breakdownSlices, burnupChart, throughputChart } from '../overview.ts';

	let { stats }: { stats: WatchStatsResponse | undefined } = $props();

	const DAY = 86_400_000;
	const card = 'flex min-w-0 flex-col overflow-hidden rounded-lg border border-[var(--ds-line)] bg-card';
	const date = (ms: number) => new Date(ms).toLocaleDateString(undefined, { month: 'short', day: 'numeric' });
	// The server sends both: 12 weeks, and the last 28 days.
	let per = $state('day');
	const throughput = $derived(
		per === 'week'
			? throughputChart((stats?.throughput ?? []).map((w) => ({ ...w, startMs: w.weekStartMs })), date)
			: throughputChart((stats?.throughputDays ?? []).map((d) => ({ ...d, startMs: d.dayStartMs })), date)
	);
	let by = $state('state');
	const slices = $derived(
		by === 'milestone'
			? breakdownSlices(stats?.breakdownMilestone ?? [], NO_MILESTONE)
			: breakdownSlices((by === 'state' ? stats?.breakdownState : stats?.breakdownLane) ?? [])
	);
	const pulse = $derived(stats?.pulse);
	const first = $derived(Number(pulse?.firstDayMs ?? 0));
	// The server sends 12 weeks; the range only picks how many of them show.
	let range = $state('4');
	const burnup = $derived(burnupChart(stats?.burnup ?? [], Number(range), date));
	const speeds = $derived([
		{ id: 'issue', label: 'Issue: opened to closed', s: stats?.speed?.issue },
		{ id: 'pr', label: 'PR: opened to merged', s: stats?.speed?.pr },
		{ id: 'goal', label: 'Goal: setup to its PR', s: stats?.speed?.goal }
	]);
</script>

<div class="flex flex-col gap-3">
	<div class="grid gap-3 lg:grid-cols-[2fr_1fr]">
		<section class={card} aria-label="Throughput">
			<PaneTitle title="Throughput" />
			<div class="flex flex-col gap-1 p-3">
				<div class="flex justify-end">
					<SegmentedControl
						label="Throughput per"
						bind:value={per}
						items={[
							{ id: 'week', label: 'Weekly' },
							{ id: 'day', label: 'Daily' }
						]}
					/>
				</div>
				<BarChart label="Issues created and closed, and PRs merged, per {per}" {...throughput} />
				<p class="m-0 font-sans text-[11px] text-muted-foreground">Merged counts Local and goal PRs.</p>
			</div>
		</section>
		<section class={card} aria-label="Breakdown">
			<PaneTitle title="Breakdown" />
			<div class="flex min-h-0 flex-1 flex-col gap-1 p-3">
				<div class="flex justify-end">
					<SegmentedControl
						label="Breakdown by"
						bind:value={by}
						items={[
							{ id: 'state', label: 'State' },
							{ id: 'lane', label: 'Lane' },
							{ id: 'milestone', label: 'Milestone' }
						]}
					/>
				</div>
				<Donut label="Open issues by {by}" {slices} />
			</div>
		</section>
	</div>
	<section class={card} aria-label="Pulse">
		<PaneTitle title="Pulse" />
		<div class="p-3">
			<Heatmap
				label="Recorded events per day"
				days={pulse?.days ?? []}
				firstWeekday={new Date(first).getDay()}
				total={pulse?.total ?? 0}
				activeDays={pulse?.activeDays ?? 0}
				dayLabel={(i) => date(first + i * DAY)}
				monthOf={(i) => new Date(first + i * DAY).toLocaleDateString(undefined, { month: 'short' })}
			/>
		</div>
	</section>
	<section aria-label="Speed" class="grid gap-3 md:grid-cols-3">
		{#each speeds as { id, label, s } (id)}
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
					bind:value={range}
					items={[
						{ id: '2', label: '2 weeks' },
						{ id: '4', label: '4 weeks' },
						{ id: '12', label: '12 weeks' }
					]}
				/>
			</div>
			<LineChart label="Open work: scope and done per day" {...burnup} />
		</div>
	</section>
</div>
