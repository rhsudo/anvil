// The charts' geometry and text alternatives (charts.ts): what each chart component draws and reads out.
import assert from 'node:assert/strict';
import { test } from 'node:test';
import {
	HEAT_CLASS,
	SERIES_FILL,
	bandAt,
	barChart,
	chartTable,
	chartWords,
	dayAt,
	dayWords,
	donutArcs,
	donutSummary,
	foldSeries,
	foldSlices,
	heatLevels,
	axisTicks,
	heatmapCells,
	heatmapMonths,
	heatmapSummary,
	lineChart,
	pairsTable,
	pointAt,
	sliceAt,
	sliceWords,
	softNames,
	sparklinePoints,
	sparklineSummary
} from './charts.ts';

void test('bars: empty data draws nothing and scales against 1', () => {
	const c = barChart([], [], undefined, 100, 50);
	assert.deepEqual([c.rects, c.line, c.max], [[], '', 1]);
	const zeros = barChart(['a'], [{ label: 'Created', values: [0] }], undefined, 100, 50);
	assert.equal(zeros.max, 1);
	assert.equal(zeros.rects[0].h, 0);
});

void test('bars: one value fills the plot height, anchored at the baseline', () => {
	const c = barChart(['w1'], [{ label: 'Created', values: [4] }], undefined, 100, 50);
	assert.equal(c.rects.length, 1);
	const r = c.rects[0];
	assert.equal(r.y + r.h, 50, 'anchored at the baseline');
	assert.equal(r.h, 50 - c.top);
	assert.ok(r.x >= 0 && r.x + r.w <= 100);
});

void test('bars: many values group per category, scale to the largest bar or line value, and the line sits over the centres', () => {
	const bars = [
		{ label: 'Created', values: [2, 4, 0] },
		{ label: 'Closed', values: [1, 2, 3] }
	];
	const c = barChart(['a', 'b', 'c'], bars, { label: 'Merged', values: [8, 0, 2] }, 300, 100);
	assert.equal(c.max, 8, 'the line counts toward the scale');
	assert.equal(c.rects.length, 6);
	const plot = 100 - c.top;
	const h = (v: number) => (v / 8) * plot;
	assert.deepEqual(
		c.rects.map((r) => [r.category, r.series, r.h]),
		[
			[0, 0, h(2)],
			[0, 1, h(1)],
			[1, 0, h(4)],
			[1, 1, h(2)],
			[2, 0, h(0)],
			[2, 1, h(3)]
		]
	);
	// Bars of one category sit side by side inside its band, with a gap.
	const [a0, a1] = c.rects;
	assert.ok(a0.x + a0.w < a1.x && a1.x + a1.w <= 100);
	assert.deepEqual(
		c.points.map((p) => p.x),
		[50, 150, 250]
	);
	assert.deepEqual(
		c.points.map((p) => p.y),
		[c.top, 100, 100 - h(2)]
	);
	assert.equal(c.line, `50,${c.top} 150,100 250,${100 - h(2)}`);
});

void test('the bar chart table: a row per category, a column per series', () => {
	const t = chartTable(['Nov 9', 'Nov 16'], [
		{ label: 'Created', values: [2, 4] },
		{ label: 'Merged', values: [1, 0] }
	]);
	assert.deepEqual(t, {
		head: ['', 'Created', 'Merged'],
		rows: [
			['Nov 9', '2', '1'],
			['Nov 16', '4', '0']
		]
	});
	assert.deepEqual(chartTable([], []), { head: [''], rows: [] });
});

void test('donut: all zero or empty draws no arcs; zero slices are skipped', () => {
	assert.deepEqual(donutArcs([], 50, 30), []);
	assert.deepEqual(donutArcs([{ label: 'Open', count: 0 }], 50, 30), []);
	const arcs = donutArcs(
		[
			{ label: 'Open', count: 1 },
			{ label: 'Parked', count: 0 },
			{ label: 'In progress', count: 1 }
		],
		50,
		30
	);
	assert.deepEqual(
		arcs.map((a) => a.slice),
		[0, 2],
		'each arc keeps its slice index, so its colour follows the slice'
	);
});

void test('donut: a single slice at 100% is a full ring of two half arcs each way', () => {
	const [ring] = donutArcs([{ label: 'Open', count: 3 }], 50, 30);
	assert.equal((ring.path.match(/A/g) ?? []).length, 4);
	assert.ok(ring.path.startsWith('M 50 0 '), ring.path);
	assert.ok(ring.path.includes('M 50 20 '), 'the hole');
});

void test('donut: many slices meet end to end around the ring, clockwise from the top', () => {
	const arcs = donutArcs(
		[
			{ label: 'A', count: 1 },
			{ label: 'B', count: 1 },
			{ label: 'C', count: 2 }
		],
		50,
		30
	);
	assert.equal(arcs.length, 3);
	// A: a quarter from the top to the right; B: a quarter to the bottom; C: the half back to the top.
	assert.ok(arcs[0].path.startsWith('M 50 0 A 50 50 0 0 1 100 50 '), arcs[0].path);
	assert.ok(arcs[1].path.startsWith('M 100 50 A 50 50 0 0 1 50 100 '), arcs[1].path);
	assert.ok(arcs[2].path.startsWith('M 50 100 A 50 50 0 0 1 50 0 '), arcs[2].path);
});

void test('donut summary: each slice with its count and share; none says so', () => {
	assert.equal(
		donutSummary([
			{ label: 'Open', count: 4 },
			{ label: 'In progress', count: 2 },
			{ label: 'Parked', count: 2 }
		]),
		'Open 4 (50%), In progress 2 (25%), Parked 2 (25%)'
	);
	assert.equal(donutSummary([{ label: 'Open', count: 1 }]), 'Open 1 (100%)');
	assert.equal(donutSummary([]), 'None');
	assert.equal(donutSummary([{ label: 'Open', count: 0 }]), 'None');
});

void test('slices past the palette fold into Other, so no hue is cycled', () => {
	const s = ['a', 'b', 'c', 'd', 'e', 'f', 'g'].map((label, i) => ({ label, count: i + 1 }));
	assert.deepEqual(foldSlices(s, 5), [...s.slice(0, 4), { label: 'Other', count: 5 + 6 + 7 }]);
	assert.deepEqual(foldSlices(s.slice(0, 5), 5), s.slice(0, 5));
	assert.equal(SERIES_FILL.length, 5);
});

void test('heat levels: 0 for none, then 1–4 by quarters of the busiest day', () => {
	assert.deepEqual(heatLevels([]), []);
	assert.deepEqual(heatLevels([0, 0]), [0, 0]);
	assert.deepEqual(heatLevels([5]), [4]);
	assert.deepEqual(heatLevels([0, 1, 2, 3, 4, 5, 6, 7, 8]), [0, 1, 1, 2, 2, 3, 3, 4, 4]);
	assert.equal(HEAT_CLASS.length, 5);
	assert.equal(HEAT_CLASS[0], 'fill-muted');
});

void test('heatmap cells: a column per week, rows Monday first, the first day on its weekday', () => {
	assert.deepEqual(heatmapCells([], 1), { cells: [], weeks: 0 });
	// One day, a Wednesday (getDay 3): row 2 of the first column.
	assert.deepEqual(heatmapCells([2], 3).cells, [{ col: 0, row: 2, level: 4, value: 2, index: 0 }]);
	// 182 days from a Sunday (getDay 0): the first sits in row 6, the next Monday starts column 1.
	const days = Array.from({ length: 182 }, (_, i) => i % 3);
	const h = heatmapCells(days, 0);
	assert.equal(h.cells.length, 182);
	assert.deepEqual([h.cells[0].col, h.cells[0].row], [0, 6]);
	assert.deepEqual([h.cells[1].col, h.cells[1].row], [1, 0]);
	assert.deepEqual([h.cells[181].col, h.cells[181].row], [26, 5]);
	assert.equal(h.weeks, 27);
});

void test('axis ticks: every k-th category back from the last, at most about 7', () => {
	assert.deepEqual(axisTicks(0), []);
	assert.deepEqual(axisTicks(3), [0, 1, 2]);
	assert.deepEqual(axisTicks(12), [1, 3, 5, 7, 9, 11]);
	assert.deepEqual(axisTicks(28), [3, 7, 11, 15, 19, 23, 27]);
});

void test('heatmap months: a name where a month starts, the first one only with room for it', () => {
	// 35 days from Wednesday Jan 28: column 1 starts on Monday Feb 2, column 5 on Monday Mar 2.
	const month = (i: number) => (i < 4 ? 'Jan' : i < 32 ? 'Feb' : 'Mar');
	const { cells } = heatmapCells(new Array<number>(35).fill(0), 3);
	// Jan's column 0 is dropped: Feb starts at column 1, too close for both names.
	assert.deepEqual(heatmapMonths(cells, month), [
		{ col: 1, label: 'Feb' },
		{ col: 5, label: 'Mar' }
	]);
	assert.deepEqual(heatmapMonths([], month), []);
});

void test('heatmap summary: the total, the active days and the busiest day', () => {
	assert.equal(heatmapSummary(0, 0, undefined), 'No events');
	assert.equal(heatmapSummary(1, 1, { label: 'Nov 18', count: 1 }), '1 event on 1 active day; busiest Nov 18 with 1');
	assert.equal(
		heatmapSummary(40, 12, { label: 'Nov 18', count: 9 }),
		'40 events on 12 active days; busiest Nov 18 with 9'
	);
});

void test('sparkline: empty draws nothing; one value is a flat line across; many span the width', () => {
	assert.equal(sparklinePoints([], 100, 20), '');
	assert.equal(sparklinePoints([5], 100, 20), '0,10 100,10');
	assert.equal(sparklinePoints([0, 4, 2], 100, 20), '0,19 50,1 100,10');
	assert.equal(sparklinePoints([0, 0], 100, 20), '0,19 100,19', 'all zero sits on the floor');
});

void test('sparkline summary: first, last and highest, in the caller’s format', () => {
	const fmt = (v: number) => `${v}h`;
	assert.equal(sparklineSummary([], fmt), 'No data');
	assert.equal(sparklineSummary([3], fmt), '3h');
	assert.equal(sparklineSummary([1, 5, 2], fmt), '3 points, from 1h to 2h, highest 5h');
});

void test('bar series past the palette fold into Other, summed per category, so none is drawn without a fill', () => {
	const series = ['a', 'b', 'c', 'd', 'e', 'f'].map((label, i) => ({ label, values: [i, 1] }));
	assert.deepEqual(foldSeries(series, 5), [...series.slice(0, 4), { label: 'Other', values: [4 + 5, 2] }]);
	assert.deepEqual(foldSeries(series.slice(0, 5), 5), series.slice(0, 5));
	assert.deepEqual(foldSeries([], 5), []);
});

void test('lines: every series on one scale from 0 to the largest value, at least 1', () => {
	assert.deepEqual(lineChart([], [{ label: 'Scope', values: [] }], 100, 22), { lines: [''], max: 1 });
	// One category: a flat line across at its value.
	assert.deepEqual(lineChart(['a'], [{ label: 'Scope', values: [2] }], 100, 22), { lines: ['0,1 100,1'], max: 2 });
	const c = lineChart(
		['a', 'b', 'c'],
		[
			{ label: 'Scope', values: [2, 4, 4] },
			{ label: 'Done', values: [0, 1, 2] }
		],
		100,
		22
	);
	assert.equal(c.max, 4);
	// y = 1 + (1 - v / max) * (h - 2): the top at 1, zero at 21; Done shares Scope's scale.
	assert.deepEqual(c.lines, ['0,11 50,1 100,1', '0,21 50,16 100,11']);
	assert.deepEqual(lineChart(['a', 'b'], [{ label: 'Done', values: [0, 0] }], 100, 22).lines, ['0,21 100,21']);
});

void test('lines: a series ends at its last value, and the mark stands at its category, named in the table', () => {
	const series = [{ label: 'Scope', values: [2, 4] }];
	const mark = { index: 4, label: 'Due day 5' };
	const days = ['1', '2', '3', '4', '5'];
	assert.deepEqual(lineChart(days, series, 100, 22, mark.index), { lines: ['0,11 25,1'], max: 4, markX: 100 });
	assert.equal(lineChart(days, series, 100, 22, 1).markX, 25);
	assert.equal(lineChart(['1'], [{ label: 'Scope', values: [2] }], 100, 22, 0).markX, 50);
	assert.deepEqual(chartTable(days, series, mark).rows, [['1', '2'], ['2', '4'], ['3', ''], ['4', ''], ['5 (Due day 5)', '']]);
});

void test('a tap chooses the nearest point, and one past either end the first or last', () => {
	assert.deepEqual([-0.1, 0, 0.24, 0.26, 0.99, 1.2].map((x) => bandAt(4, x)), [0, 0, 0, 1, 3, 3]);
	// A line's points stand on both edges, so the nearest one, not the band.
	assert.deepEqual([0, 0.12, 0.13, 0.5, 1].map((x) => pointAt(5, x)), [0, 0, 1, 2, 4]);
	assert.equal(pointAt(1, 0.9), 0);
	assert.deepEqual([bandAt(0, 0.5), pointAt(0, 0.5), dayAt(0, 1, 0, 0), sliceAt([], 0.5, 0)], [undefined, undefined, undefined, undefined]);
});

void test('a tap on the ring chooses its slice, clockwise from the top, never an empty one', () => {
	const slices = [{ label: 'Open', count: 2 }, { label: 'Parked', count: 0 }, { label: 'Closed', count: 2 }, { label: 'None', count: 0 }];
	assert.equal(sliceAt(slices, 0.9, 0.5), 0, 'right');
	assert.equal(sliceAt(slices, 0.1, 0.5), 2, 'left');
	assert.equal(sliceAt(slices, 0.499999, 0), 2, 'just left of the top');
	assert.equal(sliceAt([{ label: 'Open', count: 0 }], 0.9, 0.5), undefined);
});

void test('a tap on the days finds the same day its cell draws', () => {
	const days = Array.from({ length: 30 }, () => 1);
	for (const weekday of [0, 1, 3, 6])
		for (const c of heatmapCells(days, weekday).cells) assert.equal(dayAt(days.length, weekday, c.col + 0.4, c.row + 0.4), c.index);
	// Before the first day and after the last.
	assert.deepEqual([dayAt(30, 3, 0, 0), dayAt(30, 3, 9, 6)], [0, 29]);
});

void test('a lighter category says why in its name', () => {
	assert.deepEqual(softNames(['w1', 'w2', 'w3'], { from: 1, label: 'too early' }), ['w1', 'w2 (too early)', 'w3 (too early)']);
	assert.deepEqual(softNames(['w1'], { from: 1, label: 'too early' }), ['w1']);
	assert.deepEqual(softNames(['w1']), ['w1']);
});

void test('a chosen point in words, and the rows of a table', () => {
	const series = [{ label: 'Scope', values: [2, 4] }, { label: 'Done', values: [1] }];
	assert.equal(chartWords(['Nov 1', 'Nov 2'], series, 0), 'Nov 1 · Scope 2 · Done 1');
	assert.equal(chartWords(['Nov 1', 'Nov 2'], series, 1, { index: 1, label: 'Due' }), 'Nov 2 (Due) · Scope 4');
	assert.equal(sliceWords([{ label: 'Open', count: 3 }, { label: '', count: 1 }], 1), 'None 1 (25%)');
	assert.equal(sliceWords([{ label: 'Open', count: 0 }], 0), 'Open 0 (0%)');
	assert.deepEqual([0, 1, 2].map((n) => dayWords(n, 'Nov 1')), ['No events on Nov 1', '1 event on Nov 1', '2 events on Nov 1']);
	assert.deepEqual(pairsTable(['', 'Count'], ['Open'], [3]), { head: ['', 'Count'], rows: [['Open', '3']] });
});
