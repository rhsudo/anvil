// The board's cards, shared by the Goals board and the Overview: every issue with the goal set up from it, that goal's
// groups, its lane (board.ts) and what waits on the reader.
import { ConnectError } from '@connectrpc/connect';
import { goal as goals, issue as issues } from './api.ts';
import { goalOf, laneOf, type Lane } from './board.ts';
import { proposals } from './issues.svelte.ts';
import { sessions } from './terminals.svelte.ts';
import type { Goal, GoalGroup } from '../client/anvil/v1/goal_pb.ts';
import type { Issue } from '../client/anvil/v1/issue_pb.ts';

type Board = {
	issues: Issue[];
	goals: Goal[];
	/** A ready goal's groups, by goal id: they say whether it is being built or waits on review. */
	groups: Record<string, GoalGroup[]>;
	loaded: boolean;
	error: string;
};
export const board = $state<Board>({ issues: [], goals: [], groups: {}, loaded: false, error: '' });

export async function loadBoard() {
	try {
		const [i, g] = await Promise.all([issues.listIssues({}), goals.listGoals({})]);
		board.error = '';
		board.issues = i.issues;
		board.goals = g.goals;
		board.loaded = true;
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
	return all.map(({ issue, goal }) => {
		const gs = (goal && board.groups[goal.id]) ?? [];
		const lane: Lane = laneOf(issue ?? { id: goal?.issueId ?? '', type: '', state: '' }, goal, gs);
		const proposal = goal && proposals.list.find((p) => p.sessionId === goal.sessionId);
		const needs = proposal ? `Waiting on you: the ${proposal.kind}` : lane === 'review' ? 'A pull request is ready for you' : '';
		return {
			key: issue?.id ?? goal?.id ?? '',
			repo: issue?.cwd ?? goal?.cwd ?? '',
			title: issue?.title ?? goal?.issueTitle ?? goal?.title ?? '',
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
}
export type Card = ReturnType<typeof boardCards>[number];

/** Where a card opens: its goal, else its issue. */
export const cardHref = (base: { goal: string; issue: string }, c: Card) =>
	c.goal ? `${base.goal}?id=${encodeURIComponent(c.goal.id)}` : `${base.issue}?id=${encodeURIComponent(c.issue?.id ?? '')}`;
