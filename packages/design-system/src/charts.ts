// The charts' geometry and text alternatives, pure (no DOM): the chart components only render what these return, so
// `charts.test.ts` proves what is drawn. Every class here is a literal string, so Tailwind generates it.

import type { ChartMark, ChartSoft, ChartSeries, ChartSlice } from './types.ts';

/**
 * Series fills in their fixed order, never cycled. chart-3 and chart-4 come first: the pair passes the colourblind and
 * normal-vision separation checks in light and dark; later slots lean on the legend's words and counts.
 */
export const SERIES_FILL = ['fill-chart-3', 'fill-chart-4', 'fill-chart-1', 'fill-chart-5', 'fill-chart-2'] as const;
export const SERIES_STROKE = [
	'stroke-chart-3',
	'stroke-chart-4',
	'stroke-chart-1',
	'stroke-chart-5',
	'stroke-chart-2'
] as const;
/** The same order as legend swatches. */
export const SERIES_BG = ['bg-chart-3', 'bg-chart-4', 'bg-chart-1', 'bg-chart-5', 'bg-chart-2'] as const;
/** A line over bars is a different mark in the text ink: it never needs a third hue. */
export const LINE_STROKE = 'stroke-foreground';
export const LINE_BG = 'bg-foreground';

/** Heat levels 0–4: none, then one hue light to dark. Level 1 stays apart from `muted` in dark too. */
export const HEAT_CLASS = [
	'fill-muted',
	'fill-chart-2/40',
	'fill-chart-2/60',
	'fill-chart-2/80',
	'fill-chart-2'
] as const;
export const HEAT_BG = ['bg-muted', 'bg-chart-2/40', 'bg-chart-2/60', 'bg-chart-2/80', 'bg-chart-2'] as const;

/** Two decimals, enough for a viewBox; -0 reads as 0. */
const r2 = (n: number) => Math.round(n * 100) / 100 + 0;

export interface BarRect {
	x: number;
	y: number;
	w: number;
	h: number;
	category: number;
	series: number;
	value: number;
}

export interface BarChartGeometry {
	rects: BarRect[];
	/** The line's points as an SVG `points` list; empty with no line. */
	line: string;
	points: { x: number; y: number; value: number }[];
	/** The value at the top of the plot: the largest bar or line value, at least 1. */
	max: number;
	/** Room kept above the tallest mark so a 2px line isn't clipped. */
	top: number;
}

/** Bars per category side by side in its band, all on one scale with the optional line, in a `w`×`h` viewBox. */
export function barChart(
	categories: string[],
	bars: ChartSeries[],
	line: ChartSeries | undefined,
	w: number,
	h: number
): BarChartGeometry {
	const top = 4;
	const all = [...bars.flatMap((s) => s.values), ...(line?.values ?? [])];
	const max = Math.max(1, ...all);
	const y = (v: number) => r2(h - (v / max) * (h - top));
	const band = categories.length ? w / categories.length : 0;
	const gap = 2;
	const inner = band * 0.8;
	const bw = bars.length ? Math.max(1, (inner - gap * (bars.length - 1)) / bars.length) : 0;
	const rects: BarRect[] = [];
	categories.forEach((_, c) => {
		bars.forEach((s, i) => {
			const value = s.values[c] ?? 0;
			const top = y(value);
			rects.push({
				x: r2(c * band + band * 0.1 + i * (bw + gap)),
				y: top,
				w: r2(bw),
				h: r2(h - top),
				category: c,
				series: i,
				value
			});
		});
	});
	const points = line
		? categories.map((_, c) => {
				const value = line.values[c] ?? 0;
				return { x: r2((c + 0.5) * band), y: y(value), value };
			})
		: [];
	return { rects, line: points.map((p) => `${p.x},${p.y}`).join(' '), points, max, top };
}

/** The categories an x axis names: every k-th, counted back from the last so the newest is always named, at most
 * about `most` of them. */
export function axisTicks(n: number, most = 7): number[] {
	if (n <= 0) return [];
	const every = Math.max(1, Math.ceil(n / most));
	const out: number[] = [];
	for (let c = n - 1; c >= 0; c -= every) out.unshift(c);
	return out;
}

/** A chart as a table: a row per category, a column per series; blank past a series' end. The mark's row says it. */
export function chartTable(categories: string[], series: ChartSeries[], mark?: ChartMark): { head: string[]; rows: string[][] } {
	return {
		head: ['', ...series.map((s) => s.label)],
		rows: categories.map((c, i) => [i === mark?.index ? `${c} (${mark.label})` : c, ...series.map((s) => String(s.values[i] ?? ''))])
	};
}

/** The categories' names in words and tables: a lighter one says why. */
export const softNames = (categories: string[], soft?: ChartSoft) => categories.map((c, i) => (soft && i >= soft.from ? `${c} (${soft.label})` : c));

/** Folds the bar series past `max` into one "Other", summed per category, so no series is drawn without a hue. */
export function foldSeries(series: ChartSeries[], max = SERIES_FILL.length): ChartSeries[] {
	if (series.length <= max) return series;
	const rest = series.slice(max - 1);
	const length = Math.max(...rest.map((s) => s.values.length));
	const values = Array.from({ length }, (_, i) => rest.reduce((n, s) => n + (s.values[i] ?? 0), 0));
	return [...series.slice(0, max - 1), { label: 'Other', values }];
}

/** Folds the slices past `max` into one "Other", so no hue is cycled. */
export function foldSlices(slices: ChartSlice[], max = SERIES_FILL.length): ChartSlice[] {
	if (slices.length <= max) return slices;
	const rest = slices.slice(max - 1).reduce((n, s) => n + s.count, 0);
	return [...slices.slice(0, max - 1), { label: 'Other', count: rest }];
}

/** A point on a circle of radius `rad` around (`r`, `r`), `a` radians clockwise from the top. */
const at = (r: number, rad: number, a: number) => `${r2(r + rad * Math.sin(a))} ${r2(r - rad * Math.cos(a))}`;

/** A path per non-zero slice, clockwise from the top, in a `2r` square; `inner` is the hole's radius. */
export function donutArcs(slices: ChartSlice[], r: number, inner: number): { path: string; slice: number }[] {
	const total = slices.reduce((n, s) => n + Math.max(0, s.count), 0);
	if (total === 0) return [];
	const shown = slices.map((s, slice) => ({ s, slice })).filter(({ s }) => s.count > 0);
	if (shown.length === 1) {
		// An arc from a point to itself draws nothing: a full ring is two half arcs, out and in.
		const path =
			`M ${at(r, r, 0)} A ${r} ${r} 0 1 1 ${at(r, r, Math.PI)} A ${r} ${r} 0 1 1 ${at(r, r, 0)} Z ` +
			`M ${at(r, inner, 0)} A ${inner} ${inner} 0 1 0 ${at(r, inner, Math.PI)} A ${inner} ${inner} 0 1 0 ${at(r, inner, 0)} Z`;
		return [{ path, slice: shown[0].slice }];
	}
	let from = 0;
	return shown.map(({ s, slice }) => {
		const to = from + (s.count / total) * 2 * Math.PI;
		const large = to - from > Math.PI ? 1 : 0;
		const path =
			`M ${at(r, r, from)} A ${r} ${r} 0 ${large} 1 ${at(r, r, to)} ` +
			`L ${at(r, inner, to)} A ${inner} ${inner} 0 ${large} 0 ${at(r, inner, from)} Z`;
		from = to;
		return { path, slice };
	});
}

/** "Open 4 (50%), In progress 2 (25%)…"; "None" when there is nothing. */
export function donutSummary(slices: ChartSlice[]): string {
	const total = slices.reduce((n, s) => n + s.count, 0);
	if (total === 0) return 'None';
	return slices
		.filter((s) => s.count > 0)
		.map((s) => `${s.label} ${s.count} (${Math.round((s.count / total) * 100)}%)`)
		.join(', ');
}

/** 0 for a day with none, else 1–4 by quarters of the busiest day. */
export function heatLevels(days: number[]): number[] {
	const max = Math.max(0, ...days);
	return days.map((d) => (d <= 0 ? 0 : Math.min(4, Math.max(1, Math.ceil((d / max) * 4)))));
}

export interface HeatCell {
	col: number;
	row: number;
	level: number;
	value: number;
	index: number;
}

/**
 * Each day's cell: a column per week, rows Monday first. `firstWeekday` is the first day's `Date.getDay()` (0 Sunday),
 * so the geometry itself never reads a clock.
 */
export function heatmapCells(days: number[], firstWeekday: number): { cells: HeatCell[]; weeks: number } {
	const start = (firstWeekday + 6) % 7;
	const levels = heatLevels(days);
	const cells = days.map((value, index) => {
		const pos = start + index;
		return { col: Math.floor(pos / 7), row: pos % 7, level: levels[index], value, index };
	});
	return { cells, weeks: cells.length ? cells[cells.length - 1].col + 1 : 0 };
}

/**
 * The month labels above a heatmap's columns, as a contribution graph has them: a column whose first day starts a new
 * month (by `monthOf`, a day index's month name) gets that month's name; the first column only when its month runs on
 * for at least two more weeks, so two names never crowd.
 */
export function heatmapMonths(cells: HeatCell[], monthOf: (index: number) => string): { col: number; label: string }[] {
	const out: { col: number; label: string }[] = [];
	let last = '';
	for (const c of cells) {
		if (c.row !== 0 && c.index !== 0) continue;
		const m = monthOf(c.index);
		if (m !== last) out.push({ col: c.col, label: m });
		last = m;
	}
	if (out.length > 1 && out[1].col - out[0].col < 3) out.shift();
	return out;
}

const plural = (n: number, one: string, many: string) => `${n} ${n === 1 ? one : many}`;

/** "40 events on 12 active days; busiest Nov 18 with 9". */
export function heatmapSummary(
	total: number,
	activeDays: number,
	busiest: { label: string; count: number } | undefined
): string {
	if (total === 0) return 'No events';
	const head = `${plural(total, 'event', 'events')} on ${plural(activeDays, 'active day', 'active days')}`;
	return busiest ? `${head}; busiest ${busiest.label} with ${busiest.count}` : head;
}

/** The line's points in a `w`×`h` viewBox, 1px inside top and bottom; one value is a flat line across the middle. */
export function sparklinePoints(values: number[], w: number, h: number): string {
	if (values.length === 0) return '';
	if (values.length === 1) return `0,${r2(h / 2)} ${w},${r2(h / 2)}`;
	const max = Math.max(1, ...values);
	const step = w / (values.length - 1);
	return values.map((v, i) => `${r2(i * step)},${r2(1 + (1 - v / max) * (h - 2))}`).join(' ');
}

/** "30 points, from 2h to 3h, highest 9h", each value in the caller's `format`. */
export function sparklineSummary(values: number[], format: (v: number) => string): string {
	if (values.length === 0) return 'No data';
	if (values.length === 1) return format(values[0]);
	return `${values.length} points, from ${format(values[0])} to ${format(values[values.length - 1])}, highest ${format(Math.max(...values))}`;
}

/** Lines, one per series, on one scale from 0 to the largest value (at least 1): each series' `points` for a polyline.
 * One category draws a flat line across at its value; none draws nothing. A series with fewer values than categories
 * ends at its last one. `markX` is where category `mark` stands. */
export function lineChart(
	categories: string[],
	series: ChartSeries[],
	w: number,
	h: number,
	mark?: number
): { lines: string[]; max: number; markX?: number } {
	const max = Math.max(1, ...series.flatMap((s) => s.values));
	const y = (v: number) => r2(1 + (1 - v / max) * (h - 2));
	const n = categories.length;
	const x = (i: number) => (n > 1 ? r2((i * w) / (n - 1)) : w / 2);
	const lines = series.map((s) => {
		const values = s.values.slice(0, n);
		if (n === 1 && values.length) return `0,${y(values[0])} ${w},${y(values[0])}`;
		return values.map((v, i) => `${x(i)},${y(v)}`).join(' ');
	});
	return mark === undefined ? { lines, max } : { lines, max, markX: x(mark) };
}

/* Choosing a point: where a tap lands, what it says, and every point as a table. */

const within = (i: number, n: number) => (n > 0 ? Math.min(n - 1, Math.max(0, i)) : undefined);
/** The bar band under a tap, `x` across the plot (0–1). */
export const bandAt = (n: number, x: number) => within(Math.floor(x * n), n);
/** The line's nearest point to a tap, `x` across the plot (0–1). */
export const pointAt = (n: number, x: number) => within(Math.round(x * (n - 1)), n);
/** The slice under a tap at `x`, `y` in the ring's square (0–1), by its angle: the hole and the corners count too. */
export function sliceAt(slices: ChartSlice[], x: number, y: number): number | undefined {
	const total = slices.reduce((n, s) => n + Math.max(0, s.count), 0);
	if (!total) return undefined;
	const turn = (Math.atan2(x - 0.5, 0.5 - y) / (2 * Math.PI) + 1) % 1;
	let to = 0;
	const hit = slices.findIndex((s) => (to += Math.max(0, s.count) / total) > turn);
	return hit < 0 ? slices.findLastIndex((s) => s.count > 0) : hit;
}
/** The day nearest to a tap, at `col`, `row` of the grid (their fractions say where in a cell). */
export function dayAt(n: number, firstWeekday: number, col: number, row: number): number | undefined {
	return within(Math.floor(col) * 7 + Math.min(6, Math.max(0, Math.floor(row))) - ((firstWeekday + 6) % 7), n);
}

/** A category's numbers in words: "Nov 18 · Created 2 · Closed 1"; a series that ended before it is left out. */
export const chartWords = (categories: string[], series: ChartSeries[], i: number, mark?: ChartMark) =>
	[i === mark?.index ? `${categories[i]} (${mark.label})` : categories[i], ...series.flatMap((s) => (s.values[i] === undefined ? [] : [`${s.label} ${s.values[i]}`]))].join(' · ');
/** "Open 4 (50%)". */
export function sliceWords(slices: ChartSlice[], i: number): string {
	const total = slices.reduce((n, s) => n + s.count, 0);
	return `${slices[i].label || 'None'} ${slices[i].count} (${total ? Math.round((slices[i].count / total) * 100) : 0}%)`;
}
/** "3 events on Nov 18". */
export const dayWords = (count: number, day: string) => `${count === 0 ? 'No' : count} ${count === 1 ? 'event' : 'events'} on ${day}`;

/** Names and their values as a table's rows, in the caller's words. */
export const pairsTable = (head: [string, string], names: string[], values: (string | number)[]): { head: string[]; rows: string[][] } => ({
	head,
	rows: names.map((name, i) => [name, String(values[i])])
});
