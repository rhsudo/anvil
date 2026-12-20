// The Overview's filter and shaping helpers. The server counts every number (WatchStats); these choose which of the
// lists the page already holds follow the repository filter, and put the counted numbers into words and chart shapes.
import type { Tone } from '@anvil/design-system';
import type {
	DashboardIssueState,
	DashboardMainCi,
	DashboardNow,
	DashboardSlice,
	DashboardWeek,
	MainCiState,
	PrCiState
} from '../client/anvil/v1/overview_pb.ts';
import type { BurnupDay } from '../client/anvil/v1/issue_pb.ts';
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

/** Breakdown slices, the lane with no name as the Inbox. */
export const breakdownSlices = (slices: Pick<DashboardSlice, 'label' | 'count'>[]) =>
	slices.map((s) => ({ label: s.label || 'Inbox', count: s.count }));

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
