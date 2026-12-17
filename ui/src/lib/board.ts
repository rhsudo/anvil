// The Goals page's board: where an issue sits on the way from inbox to done, decided from what Anvil recorded (its
// state, the goal set up from it, that goal's groups). Nothing is dragged: a card moves when its work does.

export type Lane = 'inbox' | 'shaping' | 'building' | 'review' | 'done' | 'ideas' | 'parked';

type IssueLike = { id: string; type: string; state: string };
type GoalLike = { issueId: string; progress: string; continuedById: string };
type GroupLike = { state: string };

/** Where an issue with no lane is: its repository's last lane on the board, never a lane's name. */
export const INBOX = 'Inbox';

/** Lanes in their repository's order (`order`: its lanes' names, from ListLanes), names it lacks after them, and the
 * Inbox last. */
export function laneOrder(order: string[]) {
	const at = (l: string) => {
		const i = order.indexOf(l);
		return i < 0 ? order.length : i;
	};
	return (a: string, b: string): number => {
		if (a === b) return 0;
		if (a === INBOX) return 1;
		if (b === INBOX) return -1;
		return at(a) - at(b) || a.localeCompare(b, undefined, { numeric: true });
	};
}

/** Whether a repository linked to itsaplan offers filing there: unless itsaplan's status is known and signed out (not
 * read yet, or unreadable, filing is offered and says why it fails). */
export const mayFile = (status: { signedIn: boolean } | undefined) => !status || status.signedIn;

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
	if (goal?.progress === 'setup' || goal?.progress === 'facts_accepted') return 'shaping';
	if (goal?.progress === 'ready') {
		// A group whose session closed has its pull request open: that waits on review, unless another is being built.
		if (groups.some((g) => g.state === 'running')) return 'building';
		if (groups.some((g) => g.state === 'closed')) return 'review';
		return 'building';
	}
	return issue.type === 'idea' ? 'ideas' : 'inbox';
}
