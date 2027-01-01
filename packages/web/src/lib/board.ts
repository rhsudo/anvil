// The Goals page's board: where an issue sits on the way from inbox to done, decided from what Anvil recorded (its
// state, the goal set up from it, that goal's groups). Nothing is dragged: a card moves when its work does.

import type { Tone } from '@anvil/design-system';

export type Lane = 'inbox' | 'shaping' | 'building' | 'review' | 'done' | 'parked';

type IssueLike = { id: string; type: string; state: string };
type GoalLike = { issueId: string; progress: string; continuedById: string };
type GroupLike = { state: string };

/** The board's last group in a repository: its issues with no lane. Never a lane's name. */
export const NO_LANE = 'No lane';

/** The Milestones tab's last group: the issues with no milestone. Never a milestone's name. */
export const NO_MILESTONE = 'No milestone';

const two = (n: number) => String(n).padStart(2, '0');
/** Past its due day (YYYY-MM-DD; empty for none) where the reader is: the due day itself is still in time. */
export const overdue = (due: string, now = new Date()) => !!due && due < `${now.getFullYear()}-${two(now.getMonth() + 1)}-${two(now.getDate())}`;
/** A due day as the reader writes dates: the same day in every time zone. */
export const dueDate = (due: string) => dayOf(`${due}T00:00`);
/** The day of a moment, where the reader is. */
export const dayOf = (at: string | number) => new Date(at).toLocaleDateString(undefined, { year: 'numeric', month: 'short', day: 'numeric' });

/** Lanes in their repository's order (`order`: its lanes' names, from ListLanes; the reader's, never a number in a
 * name), names it lacks after them by name, and `none` last. */
export function laneOrder(order: string[], none = NO_LANE) {
	const at = (l: string) => {
		const i = order.indexOf(l);
		return i < 0 ? order.length : i;
	};
	return (a: string, b: string): number => {
		if (a === b) return 0;
		if (a === none) return 1;
		if (b === none) return -1;
		return at(a) - at(b) || a.localeCompare(b);
	};
}

/** A lane's goal statement in one line: its first line with words, without a heading's `#`s. */
export const laneLine = (goal: string) =>
	goal
		.split('\n')
		.map((l) => l.replace(/^\s*#+\s*/, '').trim())
		.find((l) => l) ?? '';

/** A goal's state (Rust's `GoalState`), as its pill's colour. */
export const GOAL_TONES: Record<string, Tone> = {
	setup: 'info',
	talking_it_through: 'warn',
	setup_cancelled: 'warn',
	not_started: 'muted',
	building: 'info',
	final_checks: 'info',
	waiting_on_ci: 'warn',
	waiting_to_merge: 'ok',
	ended: 'muted',
	done: 'merged'
};

/** What a setup card's Talk it through does, as its button's title. */
export const TALK_HINT = 'Decide nothing yet: the session stops proposing and talks with you in its terminal. What you filled in goes along as drafts.';

/** A goal's state in words: "waiting on CI", as goal_status says it. */
export const goalWords = (state: string) => state.replaceAll('_', ' ').replace(/\bci\b/, 'CI');

/** A goal still running (being set up or built), as Anvil's progress names it. */
const RUNNING = ['setup', 'ready'];

/** The issue's running goals, from every goal listed. */
export const runningGoals = <G extends GoalLike>(goals: G[], issueId: string) => goals.filter((g) => g.issueId === issueId && RUNNING.includes(g.progress));

export const PRIORITIES = ['urgent', 'high', 'medium', 'low'];
/** Urgent first; no priority after low. */
export const priorityRank = (p: string) => {
	const i = PRIORITIES.indexOf(p);
	return i < 0 ? PRIORITIES.length : i;
};

/** A search: every word of the query appears somewhere in the fields, case aside. An empty query matches all. */
export function matches(fields: string[], query: string): boolean {
	const hay = fields.join(' ').toLowerCase();
	return query.toLowerCase().split(/\s+/).filter(Boolean).every((w) => hay.includes(w));
}

/** The goal an issue set up: the latest one (a continued goal gives way to the goal continuing it). */
export function goalOf<G extends GoalLike>(issue: IssueLike, goals: G[]): G | undefined {
	const of = goals.filter((g) => g.issueId === issue.id);
	return of.find((g) => !g.continuedById) ?? of[0];
}

/** Its lane: done or parked by its own state first, then by its goal's progress and its groups. */
export function laneOf(issue: IssueLike, goal: GoalLike | undefined, groups: GroupLike[]): Lane {
	if (issue.state === 'closed' || goal?.progress === 'done' || goal?.progress === 'ended') return 'done';
	if (issue.state === 'parked') return 'parked';
	if (goal?.progress === 'setup') return 'shaping';
	if (goal?.progress === 'ready') {
		// A group whose session closed has its pull request open: that waits on review, unless another is being built.
		if (groups.some((g) => g.state === 'running')) return 'building';
		if (groups.some((g) => g.state === 'closed')) return 'review';
		return 'building';
	}
	return 'inbox';
}

/** The Ready for work tab's groups: queue it, set its goal up, or wait for its turn. */
export type ReadyGroup = 'queue' | 'goal' | 'queued';

/** Where an issue sits in the Ready for work tab, from Anvil's own marks: the reader's ready, its goal's progress and
 * state, and its place in the work queue. Undefined for one being built, finished, parked or not ready. An approved goal
 * counts before its issue is marked ready, so it is never lost; so does a goal still in setup. */
export function readyGroup(issue: IssueLike & { ready: boolean }, goal: (GoalLike & { state: string }) | undefined, inQueue?: 'queued' | 'running'): ReadyGroup | undefined {
	if (issue.state === 'closed' || issue.state === 'parked' || inQueue === 'running') return undefined;
	if (inQueue) return 'queued';
	if (goal?.progress === 'ready') return goal.state === 'not_started' ? 'queue' : undefined;
	if (goal?.progress === 'setup') return 'goal';
	// In progress with no goal, the reader works on it by hand; with a setup that stopped, it needs one again.
	const waits = issue.state === 'open' || goal?.progress === 'setup_failed' || goal?.progress === 'setup_cancelled';
	if (!issue.ready || !waits) return undefined;
	return issue.type === 'bug' || issue.type === 'correction' ? 'queue' : 'goal';
}
