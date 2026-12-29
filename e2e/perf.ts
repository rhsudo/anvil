import { test, type Page } from '@playwright/test';

// Perf measures for e2e/perf.spec.ts: reported, never enforced. CI runners are too noisy for timing budgets (the donor
// found the same and enforced them only on a quiet machine), so a value over its budget is a line in the log and an
// annotation on the test, not a failure. See docs/continuous-integration.md, Performance. One spec enforces a limit of
// its own on what `observe` records: long-log.spec.ts, where the bug it guards against froze the page for good.

const shown = (v: number) => Math.round(v * 10) / 10;

/** Logs `[perf] name: value unit (budget N)`, marks it over budget when it is, and adds it to the test's annotations.
 * Throws only on a value that is not a number: that is a broken measurement, not a slow one. */
export function logPerf(name: string, value: number, budget?: number, unit = 'ms') {
	if (!Number.isFinite(value)) throw new Error(`[perf] ${name}: measured ${String(value)}, not a number`);
	const over = budget !== undefined && value > budget;
	const line = `[perf] ${name}: ${shown(value)} ${unit}${budget === undefined ? '' : ` (budget ${budget} ${unit})`}${over ? ' over budget (report-only)' : ''}`;
	console.log(line);
	test.info().annotations.push({ type: over ? 'perf over budget' : 'perf', description: line });
}

/** Records Event Timing entries (input to next paint) and long tasks from page load on. */
export async function observe(page: Page) {
	await page.addInitScript(() => {
		const w = window as unknown as { __perf: { events: { name: string; at: number; ms: number }[]; tasks: { at: number; ms: number }[] } };
		w.__perf = { events: [], tasks: [] };
		new PerformanceObserver((list) => {
			for (const e of list.getEntries()) w.__perf.events.push({ name: e.name, at: e.startTime, ms: e.duration });
		}).observe({ type: 'event', durationThreshold: 16, buffered: true } as PerformanceObserverInit);
		new PerformanceObserver((list) => {
			for (const e of list.getEntries()) w.__perf.tasks.push({ at: e.startTime, ms: e.duration });
		}).observe({ type: 'longtask', buffered: true });
	});
}

const now = (page: Page) => page.evaluate(() => performance.now());
/** Two frames: whatever the last input changed has painted, and its Event Timing entry is in. */
const painted = (page: Page) => page.evaluate(() => new Promise<void>((r) => requestAnimationFrame(() => requestAnimationFrame(() => r()))));

/** Runs `act` (which waits for its own result) and returns what happened meanwhile: the slowest input's Event Timing
 * duration (input to the next paint; 0 when every input painted within 16 ms, the browser's floor), each input's
 * duration, the long tasks, and `wall`: Node's clock from the input to the paint after `act`'s result showed. In this
 * app a click paints at once and its data comes later, so `wall` is the one that says how long the reader waited. */
export async function during(page: Page, act: () => Promise<unknown>, inputs = /^(click|keydown|keyup|keypress|input|pointerdown|pointerup|change)$/) {
	const from = await now(page);
	const started = performance.now();
	await act();
	await painted(page);
	const wall = performance.now() - started;
	await page.waitForTimeout(50);
	const seen = await page.evaluate(
		([from, source]) => {
			const p = (window as unknown as { __perf: { events: { name: string; at: number; ms: number }[]; tasks: { at: number; ms: number }[] } }).__perf;
			const events = p.events.filter((e) => e.at >= from && new RegExp(source).test(e.name)).map((e) => e.ms);
			const tasks = p.tasks.filter((t) => t.at >= from).map((t) => t.ms);
			return { slowest: Math.max(0, ...events), events, tasks, longest: Math.max(0, ...tasks) };
		},
		[from, inputs.source] as const
	);
	return { ...seen, wall };
}

/** Wall-clock milliseconds for `act`, through its result and the paint after it. Timed in Node: a navigation restarts
 * the page's clock. */
export async function wall(page: Page, act: () => Promise<unknown>) {
	const from = performance.now();
	await act();
	await painted(page);
	return performance.now() - from;
}

export const p90 = (xs: number[]) => (xs.length ? [...xs].sort((a, b) => a - b)[Math.min(xs.length - 1, Math.floor(xs.length * 0.9))] : 0);
