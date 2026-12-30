<script lang="ts">
	// The Overview's charts on a phone, one under the other: each with its choices, the numbers of the point tapped, and all of
	// them in a table. The choices and what each draws are charts.svelte.ts's.
	import { BarChart, Donut, Heatmap, LineChart, PhoneChart, PhoneRow, PhoneSelect, Sparkline, chartTable, chartWords, dayWords, foldSlices, pairsTable, sliceWords } from '@anvil/design-system';
	import { short } from '#lib/duration.ts';
	import { BY, PER, RANGE, type Charts } from './charts.svelte.ts';
	import { subjectHref, workWords } from './words.ts';

	let { charts }: { charts: Charts } = $props();

	/** The point chosen on each chart; another choice of what it shows forgets it. */
	let chosen = $state<Record<string, number | undefined>>({});
	const choose = (chart: string) => (i: number) => (chosen[chart] = i);
	/** The chosen point's words, unless the chart has none there (any more). */
	const words = (chart: string, n: number, say: (i: number) => string) => {
		const i = chosen[chart];
		return i === undefined || i >= n ? undefined : say(i);
	};
	const options = (list: { id: string; label: string }[]) => list.map((o) => ({ value: o.id, label: o.label }));
	const names = (list: { id: string; label: string }[], id: string) => list.find((o) => o.id === id)?.label ?? '';

	const t = $derived(charts.throughput);
	const lines = $derived([...t.bars, t.line]);
	const slices = $derived(foldSlices(charts.slices));
	const m = $derived(charts.milestoneBurnup?.chart ?? { categories: [], series: [], mark: undefined });
	const pulse = $derived(charts.pulse);
	/** Weeks side by side: the year goes on below. */
	const WEEKS = 27;
	const took = (ms: number) => (ms ? short(ms) : 'none');
</script>

{#snippet pick(chart: string, label: string, value: string, list: { value: string; label: string }[], set: (v: string) => void)}
	<div class="-mx-3.5 border-t border-border">
		<PhoneSelect
			{label}
			{value}
			options={list}
			onchange={(v: string) => {
				chosen[chart] = undefined;
				set(v);
			}}
		/>
	</div>
{/snippet}

<div class="flex flex-col gap-4 p-4">
	<PhoneChart title="Throughput" words={words('throughput', t.categories.length, (i) => chartWords(t.categories, lines, i))} table={chartTable(t.categories, lines)}>
		{#snippet choices()}{@render pick('throughput', 'Throughput per', charts.per, options(PER), (v) => (charts.per = v))}{/snippet}
		<BarChart label="Issues created and closed, and PRs merged, per {charts.per}" {...t} chosen={chosen.throughput} onchoose={choose('throughput')} />
		<p class="text-[13px] text-muted-foreground">Merged counts Local and goal PRs.</p>
	</PhoneChart>

	<PhoneChart title="Breakdown" words={words('breakdown', slices.length, (i) => sliceWords(slices, i))} table={pairsTable([names(BY, charts.by), 'Open issues'], charts.slices.map((s) => s.label), charts.slices.map((s) => s.count))}>
		{#snippet choices()}{@render pick('breakdown', 'Breakdown by', charts.by, options(BY), (v) => (charts.by = v))}{/snippet}
		<Donut label="Open issues by {charts.by}" slices={charts.slices} chosen={chosen.breakdown} onchoose={choose('breakdown')} />
	</PhoneChart>

	<PhoneChart title="Held up after merge" words={charts.week?.words} hint="Tap a week to list its work." table={chartTable(charts.heldUpNames, charts.heldUp.bars)}>
		{#if charts.heldUp.categories.length}<BarChart label="Work merged per week, and what needed a fix later" {...charts.heldUp} chosen={charts.week?.at} onchoose={charts.chooseWeek} />{/if}
		<p class="text-[13px] text-muted-foreground">{charts.heldUpNote}</p>
		{#snippet detail()}
			{#if charts.week}
				<ul class="-mx-3.5 max-h-[60vh] overflow-y-auto">
					{#each charts.week.work as w (w.subjectId)}
						<li data-testid="held-up-work"><PhoneRow title={w.title} sub={workWords(w)} href={subjectHref(w)} /></li>
					{:else}
						<li class="px-3.5 text-[14px] text-muted-foreground">Nothing merged that week.</li>
					{/each}
				</ul>
			{/if}
		{/snippet}
	</PhoneChart>

	<PhoneChart title="Milestone burnup" words={words('milestone', m.categories.length, (i) => chartWords(m.categories, m.series, i, m.mark))} table={chartTable(m.categories, m.series, m.mark)}>
		{#snippet choices()}{#if charts.milestone}{@render pick('milestone', 'Milestone', String(charts.milestone.id), charts.milestones, (v) => (charts.picked = v))}{/if}{/snippet}
		{#if charts.milestone && charts.milestoneBurnup}
			<LineChart label="{charts.milestone.name}: scope and done per day" {...m} chosen={chosen.milestone} onchoose={choose('milestone')} />
			{#if charts.milestoneBurnup.note}<p class="text-[13px] text-muted-foreground" data-testid="due-note">{charts.milestoneBurnup.note}</p>{/if}
		{:else}
			<p class="text-[14px] text-muted-foreground">An unfinished milestone's scope and done issues show here.</p>
		{/if}
	</PhoneChart>

	<PhoneChart title="Pulse" words={words('pulse', pulse.days.length, (i) => dayWords(pulse.days[i], pulse.dayLabel(i)))} table={pairsTable(['Day', 'Events'], pulse.days.map((_, i) => pulse.dayLabel(i)), pulse.days)}>
		<Heatmap label="Recorded events per day" {...pulse} wrap={WEEKS} chosen={chosen.pulse} onchoose={choose('pulse')} />
	</PhoneChart>

	{#each charts.speeds as { id, label, s } (id)}
		{@const points = (s?.points ?? []).map(Number)}
		{@const at = (i: number) => charts.speedDay(i, points.length)}
		<PhoneChart title={label} words={words(id, points.length, (i) => `${at(i)} · ${took(points[i])}`)} table={pairsTable(['Day', 'Median'], points.map((_, i) => at(i)), points.map(took))}>
			<p class="flex items-baseline gap-2"><b class="text-[22px] font-[650]">{s?.count ? short(Number(s.medianMs)) : '–'}</b><span class="text-[13px] text-muted-foreground">Median of {s?.count ?? 0} in 30 days</span></p>
			<Sparkline label="{label}, daily median" values={points} format={took} pointLabel={at} chosen={chosen[id]} onchoose={choose(id)} />
		</PhoneChart>
	{/each}

	<PhoneChart title="Burnup" words={words('burnup', charts.burnup.categories.length, (i) => chartWords(charts.burnup.categories, charts.burnup.series, i))} table={chartTable(charts.burnup.categories, charts.burnup.series)}>
		{#snippet choices()}{@render pick('burnup', 'Burnup range', charts.range, options(RANGE), (v) => (charts.range = v))}{/snippet}
		<LineChart label="Open work: scope and done per day" {...charts.burnup} chosen={chosen.burnup} onchoose={choose('burnup')} />
	</PhoneChart>
</div>
