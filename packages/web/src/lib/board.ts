// The Goals page's board: where an issue sits on the way from inbox to done, decided from what Anvil recorded (its
// state, the goal set up from it, that goal's groups). Nothing is dragged: a card moves when its work does.

import type { Tone } from '@anvil/design-system';

export type Lane = 'inbox' | 'shaping' | 'building' | 'review' | 'done' | 'parked';

type IssueLike = { id: string; type: string; state: string };
type GoalLike = { issueId: string; progress: string; continuedById: string };
type GroupLike = { state: string };

/** The board's last group in a repository: its issues with no lane. Never a lane's name. */
export const NO_LANE = 'No lane';

/** Lanes in their repository's order (`order`: its lanes' names, from ListLanes; the reader's, never a number in a
 * name), names it lacks after them by name, and no lane last. */
export function laneOrder(order: string[]) {
	const at = (l: string) => {
		const i = order.indexOf(l);
		return i < 0 ? order.length : i;
	};
	return (a: string, b: string): number => {
		if (a === b) return 0;
		if (a === NO_LANE) return 1;
		if (b === NO_LANE) return -1;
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
	setup_cancelled: 'warn',
	not_started: 'muted',
	building: 'info',
	final_checks: 'info',
	waiting_on_ci: 'warn',
	waiting_to_merge: 'ok',
	ended: 'muted',
	done: 'merged'
};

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
