// The Overview's charts, once for both layouts: the reader's choices, and each chart as it is drawn. The server counted
// every number and sends every range; a choice only picks what shows.
import type { WatchStatsResponse } from '../../client/anvil/v1/overview_pb.ts';
import { NO_MILESTONE } from '#lib/board.ts';
import { breakdownSlices, burnupChart, milestoneBurnup, throughputChart } from '#lib/overview.ts';
import { day, month, weekday } from './words.ts';

const DAY = 86_400_000;

export class Charts {
	readonly #from: () => WatchStatsResponse | undefined;
	readonly #d = $derived.by(() => this.#from());

	/** Throughput per: `week` (12 of them) or `day` (the last 28). */
	per = $state('day');
	readonly throughput = $derived(
		this.per === 'week'
			? throughputChart((this.#d?.throughput ?? []).map((w) => ({ ...w, startMs: w.weekStartMs })), day)
			: throughputChart((this.#d?.throughputDays ?? []).map((d) => ({ ...d, startMs: d.dayStartMs })), day)
	);
	/** Breakdown by: `state`, `lane` or `milestone`. */
	by = $state('state');
	readonly slices = $derived(
		this.by === 'milestone'
			? breakdownSlices(this.#d?.breakdownMilestone ?? [], NO_MILESTONE)
			: breakdownSlices((this.by === 'state' ? this.#d?.breakdownState : this.#d?.breakdownLane) ?? [])
	);
	readonly #firstDay = $derived(Number(this.#d?.pulse?.firstDayMs ?? 0));
	readonly pulse = $derived({
		days: this.#d?.pulse?.days ?? [],
		firstWeekday: weekday(this.#firstDay),
		total: this.#d?.pulse?.total ?? 0,
		activeDays: this.#d?.pulse?.activeDays ?? 0,
		dayLabel: (i: number) => day(this.#firstDay + i * DAY),
		monthOf: (i: number) => month(this.#firstDay + i * DAY)
	});
	readonly speeds = $derived([
		{ id: 'issue', label: 'Issue: opened to closed', s: this.#d?.speed?.issue },
		{ id: 'pr', label: 'PR: opened to merged', s: this.#d?.speed?.pr },
		{ id: 'goal', label: 'Goal: setup to its PR', s: this.#d?.speed?.goal }
	]);
	/** The day of a speed's point: its last is today's, as the pulse's is. */
	speedDay = (i: number, points: number) => this.pulse.dayLabel(this.pulse.days.length - points + i);
	/** The burnup's weeks: `2`, `4` or `12`. */
	range = $state('4');
	readonly burnup = $derived(burnupChart(this.#d?.burnup ?? [], Number(this.range), day));

	readonly #milestones = $derived(this.#d?.milestones ?? []);
	readonly milestones = $derived(this.#milestones.map((m) => ({ value: String(m.id), label: m.name })));
	/** The milestone picked for its burnup, by its id. */
	picked = $state('');
	/** The first until one is picked, and again once the picked one is finished or out of the filter. */
	readonly milestone = $derived(this.#milestones.find((m) => String(m.id) === this.picked) ?? this.#milestones[0]);
	readonly milestoneBurnup = $derived(this.milestone && milestoneBurnup(this.milestone, day));

	constructor(from: () => WatchStatsResponse | undefined) {
		this.#from = from;
	}
}

export const PER = [
	{ id: 'week', label: 'Weekly' },
	{ id: 'day', label: 'Daily' }
];
export const BY = [
	{ id: 'state', label: 'State' },
	{ id: 'lane', label: 'Lane' },
	{ id: 'milestone', label: 'Milestone' }
];
export const RANGE = [
	{ id: '2', label: '2 weeks' },
	{ id: '4', label: '4 weeks' },
	{ id: '12', label: '12 weeks' }
];
