// The Overview's filter and shaping helpers. The server counts every number (WatchStats); these choose which of the
// lists the page already holds follow the repository filter, and put the counted numbers into words and chart shapes.
import type { Tone } from '@anvil/design-system';
import type {
	DashboardIssueState,
	DashboardForecast,
	DashboardHeldUpWeek,
	DashboardMainCi,
	DashboardMilestone,
	DashboardNow,
	DashboardSlice,
	DashboardWeek,
	MainCiState,
	PrCiState
} from '../client/anvil/v1/overview_pb.ts';
import type { BurnupDay } from '../client/anvil/v1/issue_pb.ts';
import { dueDate } from './board.ts';
import { short } from './duration.ts';

// overview.proto's enum numbers, pinned to their members by type: Node's test runner can't load generated enums.
const MAIN_CI_PENDING: MainCiState.PENDING = 2;
const MAIN_CI_PASSED: MainCiState.PASSED = 3;
const MAIN_CI_FAILED: MainCiState.FAILED = 4;
const PR_CI_PASSED: PrCiState.PASSED = 2;
const PR_CI_FAILED: PrCiState.FAILED = 3;
const ISSUE_OPEN: DashboardIssueState.OPEN = 1;
const ISSUE_IN_PROGRESS: DashboardIssueState.IN_PROGRESS = 2;
const ISSUE_CLOSED: DashboardIssueState.CLOSED = 3;
const ISSUE_PARKED: DashboardIssueState.PARKED = 4;
const FORECAST_ON_TRACK: DashboardForecast.ON_TRACK = 2;
const FORECAST_LATE: DashboardForecast.LATE = 3;
const FORECAST_FINISH: DashboardForecast.FINISH = 4;

/** Whether something in the folder `repo` shows under the filter (an added repository's folder; empty for all). */
export const inRepo = (filter: string, repo: string) => !filter || repo === filter;

/**
 * Whether a PR lane row shows under the filter: a Local PR by the folder its `local:<folder>#<number>` url names, a
 * forge PR by its `owner/name` against the chosen repository's origin (`forge`; empty with none).
 */
export function prRowInRepo(filter: string, forge: string, memberRepo: string, url: string): boolean {
	if (!filter) return true;
	if (url.startsWith('local:')) return url.slice('local:'.length, url.lastIndexOf('#')) === filter;
	return !!forge && memberRepo === forge;
}

/** Throughput as the bar chart draws it: created and closed bars, merged a line, a category per week or per day. */
export function throughputChart(
	weeks: (Pick<DashboardWeek, 'created' | 'closed' | 'merged'> & { startMs: bigint | number })[],
	label: (startMs: number) => string
) {
	return {
		categories: weeks.map((w) => label(Number(w.startMs))),
		bars: [
			{ label: 'Created', values: weeks.map((w) => w.created) },
			{ label: 'Closed', values: weeks.map((w) => w.closed) }
		],
		line: { label: 'Merged', values: weeks.map((w) => w.merged) }
	};
}

/** Merged work as the bar chart draws it: what merged each week and what of it needed a fix, the weeks too early to
 * tell lighter. */
export function heldUpChart(weeks: Pick<DashboardHeldUpWeek, 'weekStartMs' | 'work' | 'tooEarly'>[], label: (startMs: number) => string) {
	const early = weeks.findIndex((w) => w.tooEarly);
	return {
		categories: weeks.map((w) => label(Number(w.weekStartMs))),
		bars: [
			{ label: 'Merged', values: weeks.map((w) => w.work.length) },
			{ label: 'Needed a fix', values: weeks.map((w) => w.work.filter((x) => x.neededFix).length) }
		],
		soft: early < 0 ? undefined : { from: early, label: 'too early to tell' }
	};
}

/** What the chart leaves out, and why some weeks are lighter. */
export function heldUpNote(sinceMs: number, weeks: Pick<DashboardHeldUpWeek, 'weekStartMs'>[], label: (ms: number) => string) {
	if (!weeks.length) return "Nothing to show yet. It starts when a bug's cause is first named.";
	const left = Number(weeks[0].weekStartMs) > sinceMs ? `only the last ${weeks.length} weeks are shown` : 'the weeks before are left out';
	return `Bugs' causes are recorded since ${label(sinceMs)}; ${left}. A lighter week is too early to tell: it has one of the last 14 days in it.`;
}

/** The burnup as the line chart draws it: the last `weeks` weeks of the days the server sent (all 84 of them), scope
 * and done per day. The page picks the range; the server counted every day. */
export function burnupChart(days: Pick<BurnupDay, 'dayMs' | 'scope' | 'done'>[], weeks: number, label: (dayMs: number) => string) {
	const shown = days.slice(-weeks * 7);
	return {
		categories: shown.map((d) => label(Number(d.dayMs))),
		series: [
			{ label: 'Scope', values: shown.map((d) => d.scope) },
			{ label: 'Done', values: shown.map((d) => d.done) }
		]
	};
}

/** Breakdown slices, the one with no name as `none`: with lanes, the Inbox. */
export const breakdownSlices = (slices: Pick<DashboardSlice, 'label' | 'count'>[], none = 'Inbox') =>
	slices.map((s) => ({ label: s.label || none, count: s.count }));

/** A milestone's forecast in words. */
export function forecastWords(m: Pick<DashboardMilestone, 'forecast' | 'lateDays' | 'finish'>): { tone: Tone; text: string } {
	switch (m.forecast) {
		case FORECAST_ON_TRACK:
			return { tone: 'ok', text: 'On track' };
		case FORECAST_LATE:
			return { tone: 'danger', text: `About ${m.lateDays} ${m.lateDays === 1 ? 'day' : 'days'} late` };
		case FORECAST_FINISH:
			return { tone: 'muted', text: `Done about ${dueDate(m.finish)}` };
		default:
			return { tone: 'muted', text: 'No pace yet' };
	}
}

const DAY = 86_400_000;

/** A milestone's burnup as the line chart draws it: every day the server sent, then on to its due day when that is
 * ahead, which is marked. A due day before the first day, or over a year ahead (a mistyped one could be millions of
 * days), is said in `note` instead. */
export function milestoneBurnup(m: Pick<DashboardMilestone, 'due'> & { burnup: Pick<BurnupDay, 'dayMs' | 'scope' | 'done'>[] }, label: (ms: number) => string) {
	const { series } = burnupChart(m.burnup, m.burnup.length / 7, label);
	const first = Number(m.burnup[0]?.dayMs ?? 0);
	const sent = m.burnup.length;
	// Rounded, and each day named by its noon: a day of a clock change is an hour off.
	const at = m.due && sent ? Math.round((new Date(`${m.due}T00:00`).getTime() - first) / DAY) : undefined;
	const drawn = at !== undefined && at >= 0 && at < sent + 365;
	const categories = Array.from({ length: Math.max(sent, drawn ? at + 1 : 0) }, (_, i) => label(first + i * DAY + DAY / 2));
	const due = m.due ? `Due ${dueDate(m.due)}` : '';
	return {
		chart: { categories, series, mark: drawn ? { index: at, label: due } : undefined },
		note: drawn || at === undefined ? '' : `${due}, ${at < 0 ? "before the chart's first day" : 'over a year ahead'}.`
	};
}

/** Main's CI tile: the red repositories by name, else all green, else running, else no runs. */
export function mainCiTile(
	mainCi: Pick<DashboardMainCi, 'repo' | 'state'>[],
	name: (repo: string) => string
): { value: string; detail: string } {
	const red = mainCi.filter((c) => c.state === MAIN_CI_FAILED);
	if (red.length) return { value: `${red.length} red`, detail: red.map((c) => name(c.repo)).join(', ') };
	const pending = mainCi.filter((c) => c.state === MAIN_CI_PENDING).length;
	const detail = pending ? `${pending} running` : '';
	if (!mainCi.some((c) => c.state === MAIN_CI_PASSED)) return { value: pending ? 'Running' : 'No runs', detail };
	return { value: 'All green', detail };
}

/** A Now card's words: its group of the goal's, its step progress (0–100) and how long its session has run. */
export function nowCard(
	n: Pick<DashboardNow, 'groupN' | 'groups' | 'stepsDone' | 'stepsTotal' | 'startedMs'>,
	now: number
) {
	return {
		group: `Group ${n.groupN} of ${n.groups}`,
		progress: n.stepsTotal ? Math.round((n.stepsDone / n.stepsTotal) * 100) : 0,
		running: n.startedMs ? short(now - Number(n.startedMs)) : ''
	};
}

/** An issue state's dot: its tone and its word (colour never alone). */
export function issueStateTone(state: DashboardIssueState): { tone: Tone; word: string } {
	switch (state) {
		case ISSUE_OPEN:
			return { tone: 'open', word: 'Open' };
		case ISSUE_IN_PROGRESS:
			return { tone: 'review', word: 'In progress' };
		case ISSUE_CLOSED:
			return { tone: 'muted', word: 'Closed' };
		case ISSUE_PARKED:
			return { tone: 'warn', word: 'Parked' };
		default:
			return { tone: 'muted', word: '' };
	}
}

/** A goal PR's last CI, in words; empty with none. */
export const prCiWord = (state: PrCiState) =>
	state === PR_CI_PASSED ? 'CI passed' : state === PR_CI_FAILED ? 'CI failed' : '';

// The ledger's event kinds as the Activity feed says them; a kind not listed reads as itself, spaced.
const VERBS: Record<string, string> = {
	created: 'created',
	state: 'moved',
	ready: 'marked ready',
	lane: 'set the lane of',
	milestone: 'set the milestone of',
	queued: 'queued',
	requeued: 'requeued',
	comment: 'commented on',
	linked: 'linked a PR to',
	archived: 'archived',
	filed: 'filed',
	proposed: 'proposed',
	accepted: 'accepted',
	decided: 'decided',
	pr: 'opened',
	progress: 'recorded progress on',
	ci: 'ran CI on',
	title: 'retitled'
};

/** An activity row's verb: "You marked ready issue …". */
export const activityVerb = (what: string) => VERBS[what] ?? what.replaceAll('_', ' ');
