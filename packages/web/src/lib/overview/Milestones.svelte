<script lang="ts">
	// The unfinished milestones: a table of each one's progress, due day and forecast, beside the burnup of the one picked.
	// The server chose, ordered and counted them, for the chosen repository.
	import { resolve } from '$app/paths';
	import { LineChart, PaneTitle, ProgressBar, SelectField, toneText } from '@anvil/design-system';
	import type { DashboardMilestone } from '../../client/anvil/v1/overview_pb.ts';
	import { NO_MILESTONE, dueDate, overdue } from '../board.ts';
	import { forecastWords, milestoneBurnup } from '../overview.ts';

	let { milestones, unassigned }: { milestones: DashboardMilestone[]; unassigned: number } = $props();

	let picked = $state('');
	// The first until one is picked, and again once the picked one is finished or out of the filter.
	const shown = $derived(milestones.find((m) => String(m.id) === picked) ?? milestones[0]);
	const date = (ms: number) => new Date(ms).toLocaleDateString(undefined, { month: 'short', day: 'numeric' });
	const burnup = $derived(shown && milestoneBurnup(shown, date));
	const card = 'flex min-w-0 flex-col overflow-hidden rounded-lg border border-[var(--ds-line)] bg-card';
	const th = 'px-3 py-1.5 text-left font-medium whitespace-nowrap text-muted-foreground';
	const td = 'px-3 py-1.5 whitespace-nowrap tabular-nums';
</script>

<div class="grid gap-3 @5xl:grid-cols-[2fr_1fr]">
	<section class={card} aria-label="Milestones">
		<PaneTitle title="Milestones" count={milestones.length} />
		<div class="overflow-x-auto">
			<table class="w-full border-collapse font-sans text-[12.5px]" aria-label="Unfinished milestones">
				<thead>
					<tr>
						<th scope="col" class={th}>Milestone</th>
						<th scope="col" class={th}>Done</th>
						<th scope="col" class={th}>In progress</th>
						<th scope="col" class={th}>Due</th>
						<th scope="col" class={th}>Forecast</th>
					</tr>
				</thead>
				<tbody>
					{#each milestones as m (m.id)}
						{@const forecast = forecastWords(m)}
						{@const late = m.done < m.total && overdue(m.due)}
						<tr class="border-t border-[var(--ds-line)] hover:bg-muted" data-testid="milestone-row">
							<th scope="row" class="max-w-0 min-w-32 px-3 py-1.5 text-left font-medium">
								<!-- eslint-disable-next-line svelte/no-navigation-without-resolve -- the route is resolved; only the fragment differs -->
								<a class="block truncate text-foreground hover:underline" title={m.name} href="{resolve('/issues')}#milestone-{m.id}">{m.name}</a>
							</th>
							<td class={td}>
								<span class="flex items-center gap-2">
									<span class="w-20"><ProgressBar value={m.total ? (100 * m.done) / m.total : 0} label="{m.name}: {m.done} of {m.total} done" /></span>
									{m.done} of {m.total}
								</span>
							</td>
							<td class={td}>{m.inProgress}</td>
							<td class="{td} {late ? toneText('danger') : ''}">{m.due ? `${late ? 'overdue, ' : ''}${dueDate(m.due)}` : '–'}</td>
							<td class="{td} {toneText(forecast.tone)}">{forecast.text}</td>
						</tr>
					{:else}
						<tr class="border-t border-[var(--ds-line)]"><td colspan="5" class="{td} text-muted-foreground">No unfinished milestone. Issues makes them, on its Milestones tab.</td></tr>
					{/each}
					<tr class="border-t border-[var(--ds-line)] text-muted-foreground" data-testid="no-milestone-row">
						<th scope="row" class="px-3 py-1.5 text-left font-normal">{NO_MILESTONE}</th>
						<td colspan="4" class={td}>{unassigned} open</td>
					</tr>
				</tbody>
			</table>
		</div>
	</section>
	<section class={card} aria-label="Milestone burnup">
		<PaneTitle title="Milestone burnup" />
		<div class="flex flex-col gap-2 p-3">
			{#if shown && burnup}
				<SelectField
					ariaLabel="Milestone"
					compact
					value={String(shown.id)}
					options={milestones.map((m) => ({ value: String(m.id), label: m.name }))}
					onchange={(v: string) => (picked = v)}
				/>
				<LineChart label="{shown.name}: scope and done per day" {...burnup.chart} />
				{#if burnup.note}<p class="m-0 font-sans text-[12px] text-muted-foreground" data-testid="due-note">{burnup.note}</p>{/if}
			{:else}
				<p class="m-0 font-sans text-[12px] text-muted-foreground">An unfinished milestone's scope and done issues show here.</p>
			{/if}
		</div>
	</section>
</div>
