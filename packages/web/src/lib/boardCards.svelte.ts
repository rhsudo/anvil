// The board's cards, shared by the Goals board and the Overview: every issue with the goal set up from it, that goal's
// groups, its column (board.ts) and what waits on the reader. Signed in to itsaplan, the reader's assigned issues in
// linked projects join it: one Anvil works on carries its key and column, one it doesn't yet is a card of its own (an
// inbox card, or done once itsaplan says completed or canceled) that opens the itsaplan issue.
import { assistant } from './mode.svelte.ts';
import { ConnectError } from '@connectrpc/connect';
import { goal as goals, issue as issues, itsaplan } from './api.ts';
import { NO_LANE, goalOf, laneOf, type Lane } from './board.ts';
import { proposals } from './issues.svelte.ts';
import { sessions } from './terminals.svelte.ts';
import type { Goal, GoalGroup } from '../client/anvil/v1/goal_pb.ts';
import type { Issue, Lane as RepoLane } from '../client/anvil/v1/issue_pb.ts';
import type { ItsaplanAssigned } from '../client/anvil/v1/itsaplan_pb.ts';

type Board = {
	issues: Issue[];
	goals: Goal[];
	/** A ready goal's groups, by goal id: they say whether it is being built or waits on review. */
	groups: Record<string, GoalGroup[]>;
	/** The reader's itsaplan issues in linked projects; none when signed out or unreachable. */
	assigned: ItsaplanAssigned[];
	/** Each repository's lanes (by an issue's folder), in the reader's order, archived ones after: the board's groups
	 * follow it. */
	lanes: Record<string, RepoLane[]>;
	loaded: boolean;
	error: string;
};
export const board = $state<Board>({ issues: [], goals: [], groups: {}, assigned: [], lanes: {}, loaded: false, error: '' });

export async function loadBoard() {
	try {
		// itsaplan's cards are extra: the board shows without them when itsaplan can't be reached.
		const mine = itsaplan.listAssigned({}).then(
			(r) => r.issues,
			() => []
		);
		const [i, g, a] = await Promise.all([issues.listIssues({}), goals.listGoals({}), mine]);
		board.assigned = a;
		board.error = '';
		board.issues = i.issues;
		board.goals = g.goals;
		board.loaded = true;
		const folders = i.issues.map((x) => x.cwd).filter((c, n, all) => all.indexOf(c) === n);
		const lanes = await Promise.all(
			folders.map((cwd) =>
				issues.listLanes({ cwd, archived: true }).then(
					(r) => [cwd, r.lanes] as const,
					// A folder that's gone: its cards' lanes sort by name.
					() => [cwd, [] as RepoLane[]] as const
				)
			)
		);
		board.lanes = Object.fromEntries(lanes);
		const ready = g.goals.filter((x) => x.progress === 'ready');
		const got = await Promise.all(ready.map((x) => goals.getGoal({ id: x.id }).then((r) => [x.id, r.groups] as const)));
		board.groups = Object.fromEntries(got);
	} catch (e) {
		board.error = ConnectError.from(e).rawMessage;
	}
}

const running = (id: string) => !!id && sessions.list.some((s) => s.id === id && s.running);

/** One card per issue (a correction counts on its goal's card instead); a goal whose issue isn't listed still gets one. */
export function boardCards() {
	const corrections = board.issues.filter((i) => i.type === 'correction' && i.goalId);
	const own = board.issues.filter((i) => !(i.type === 'correction' && i.goalId));
	const orphans = board.goals.filter((g) => !g.continuedById && !own.some((i) => i.id === g.issueId));
	const all = [...own.map((i) => ({ issue: i, goal: goalOf(i, board.goals) })), ...orphans.map((g) => ({ issue: undefined, goal: g }))];
	const cards = all.map(({ issue, goal }) => {
		const gs = (goal && board.groups[goal.id]) ?? [];
		const lane: Lane = laneOf(issue ?? { id: goal?.issueId ?? '', type: '', state: '' }, goal, gs);
		const proposal = goal && proposals.list.find((p) => p.sessionId === goal.sessionId);
		const needs = proposal ? `Waiting on you: the ${proposal.kind}` : lane === 'review' ? 'A pull request is ready for you' : '';
		const there = issue?.itsaplanId ? board.assigned.find((a) => a.issue?.id === issue.itsaplanId) : undefined;
		return {
			itsaplan: issue?.itsaplanKey ? { id: issue.itsaplanId, key: issue.itsaplanKey, column: there?.column ?? '' } : undefined,
			key: issue?.id ?? goal?.id ?? '',
			repo: issue?.cwd ?? goal?.cwd ?? '',
			title: issue?.title ?? goal?.issueTitle ?? goal?.title ?? '',
			// Its lane (Anvil's own; "No lane" when none) and priority: the board groups and sorts by them.
			initiative: issue?.lane || NO_LANE,
			priority: issue?.priority ?? '',
			issue,
			goal,
			groups: gs,
			lane,
			needs,
			updated: Math.max(Number(issue?.updatedMs ?? 0), Number(goal?.updatedMs ?? 0)),
			live: running(goal?.sessionId ?? '') || gs.some((g) => running(g.sessionId)),
			corrections: goal ? corrections.filter((c) => c.goalId === goal.id).length : 0
		};
	});
	const tracked = board.issues.map((i) => i.itsaplanId).filter((id) => id);
	const untracked = board.assigned
		.filter((a) => a.issue && !tracked.includes(a.issue.id))
		.map((a) => ({
			itsaplan: { id: a.issue?.id ?? 0n, key: a.issue?.identifier ?? '', column: a.column },
			key: `itsaplan:${a.issue?.id}`,
			repo: a.path,
			title: a.issue?.title ?? '',
			initiative: NO_LANE,
			priority: '',
			issue: undefined,
			goal: undefined,
			groups: [] as GoalGroup[],
			lane: a.stateType === 'completed' || a.stateType === 'canceled' ? 'done' : 'inbox',
			needs: '',
			// No date of its own: a done one shows under Show all.
			updated: 0,
			live: false,
			corrections: 0
		}));
	// Quiet mode hides goals: a goal with no issue of its own (a lane's) has no card then; it comes back in Assistant mode.
	return [...(assistant() ? cards : cards.filter((c) => c.issue)), ...untracked];
}
export type Card = ReturnType<typeof boardCards>[number];

/** Where a card opens: its goal (not in Quiet mode, which hides goals), else its issue, else (an itsaplan issue Anvil
 * has no issue for) itsaplan's. */
export const cardHref = (base: { goal: string; issue: string; itsaplan: string }, c: Card) =>
	c.goal && assistant()
		? `${base.goal}?id=${encodeURIComponent(c.goal.id)}`
		: c.issue || !c.itsaplan
			? `${base.issue}?id=${encodeURIComponent(c.issue?.id ?? '')}`
			: `${base.itsaplan}?id=${c.itsaplan.id}`;
