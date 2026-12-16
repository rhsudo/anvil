// The Goals page's board: where an issue sits on the way from inbox to done, decided from what Anvil recorded (its
// state, the goal set up from it, that goal's groups). Nothing is dragged: a card moves when its work does.

export type Lane = 'inbox' | 'shaping' | 'building' | 'review' | 'done' | 'ideas' | 'parked';

type IssueLike = { id: string; type: string; state: string };
type GoalLike = { issueId: string; progress: string; continuedById: string };
type GroupLike = { state: string };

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
