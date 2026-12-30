// The board's cards, shared by the Goals board and the Overview: every issue with the goal set up from it, that goal's
// groups, its column (board.ts) and what waits on the reader.
import { assistant } from './mode.svelte.ts';
import { ConnectError } from '@connectrpc/connect';
import { goal as goals, issue as issues } from './api.ts';
import { NO_LANE, NO_MILESTONE, goalOf, laneOf, type Lane } from './board.ts';
import { inboxList } from './inbox.svelte.ts';
import { goalPhase } from './goalPhase.ts';
import { proposals } from './issues.svelte.ts';
import { sessions } from './terminals.svelte.ts';
import { GoalPhaseState, type Goal, type GoalGroup } from '../client/anvil/v1/goal_pb.ts';
import type { Issue, Lane as RepoLane, Milestone } from '../client/anvil/v1/issue_pb.ts';

type Board = {
	issues: Issue[];
	/** The archived issues, newest first: no cards, only the Issues page's fold. */
	archived: Issue[];
	goals: Goal[];
	/** A ready goal's groups, by goal id: they say whether it is being built or waits on review. */
	groups: Record<string, GoalGroup[]>;
	/** Each repository's lanes (by an issue's folder), in the reader's order, archived ones after: the board's groups
	 * follow it. */
	lanes: Record<string, RepoLane[]>;
	/** Every milestone, in the reader's order: no repository's, so one list. */
	milestones: Milestone[];
	loaded: boolean;
	error: string;
};
export const board = $state<Board>({ issues: [], archived: [], goals: [], groups: {}, lanes: {}, milestones: [], loaded: false, error: '' });

export async function loadBoard() {
	try {
		const [i, g, m] = await Promise.all([issues.listIssues({ archived: true }), goals.listGoals({}), issues.listMilestones({})]);
		board.error = '';
		board.issues = i.issues.filter((x) => !x.archivedMs);
		board.archived = i.issues.filter((x) => x.archivedMs);
		board.goals = g.goals;
		board.milestones = m.milestones;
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

/** Reads the board again when something that moves a goal's phase does (a proposal, a session, an inbox thread), or what
 * `more` says changes. Called once, as the page is made; `more` is undefined until it is first read. `read` is how: a page
 * may hold it back. */
export function followBoard(more: () => string | undefined = () => '', read: () => unknown = loadBoard) {
	const moves = $derived.by(() => {
		const own = more();
		if (own === undefined) return undefined;
		return [
			own,
			...proposals.list.map((p) => `${p.goalId} ${p.kind}`),
			...sessions.list.filter((s) => s.purpose).map((s) => `${s.id} ${s.running}`),
			...inboxList.threads.map((t) => `${t.id} ${t.waiting}`)
		].join('\n');
	});
	let seen: string | undefined;
	$effect(() => {
		if (moves === undefined || moves === seen) return;
		const first = seen === undefined;
		seen = moves;
		if (!first) read();
	});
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
		// The goal page's words (the server's). Agents' work, so only in Assistant mode.
		const phase = goalPhase(assistant() ? (goal?.phases ?? []) : []);
		return {
			key: issue?.id ?? goal?.id ?? '',
			repo: issue?.cwd ?? goal?.cwd ?? '',
			// A lane's goal has no issue: its issueTitle is empty.
			title: issue?.title ?? (goal?.issueTitle || goal?.title || ''),
			// Its lane (Anvil's own; "No lane" when none) and priority: the board groups and sorts by them.
			initiative: issue?.lane || NO_LANE,
			milestone: issue?.milestone || NO_MILESTONE,
			priority: issue?.priority ?? '',
			issue,
			goal,
			groups: gs,
			lane,
			phase,
			/** What waits on the reader, in the phase's words; '' when nothing does. */
			needs: phase?.state === GoalPhaseState.YOUR_TURN ? phase.line : '',
			updated: Math.max(Number(issue?.updatedMs ?? 0), Number(goal?.updatedMs ?? 0)),
			live: running(goal?.sessionId ?? '') || gs.some((g) => running(g.sessionId)),
			corrections: goal ? corrections.filter((c) => c.goalId === goal.id).length : 0
		};
	});
	// Quiet mode hides goals: a goal with no issue of its own (a lane's) has no card then; it comes back in Assistant mode.
	return assistant() ? cards : cards.filter((c) => c.issue);
}
export type Card = ReturnType<typeof boardCards>[number];

/** Where a card opens: its issue, whose page leads to its goal; a goal with no issue of its own (a lane's), the goal. */
export const cardHref = (base: { goal: string; issue: string }, c: Card) =>
	c.issue ? `${base.issue}?id=${encodeURIComponent(c.issue.id)}` : `${base.goal}?id=${encodeURIComponent(c.goal?.id ?? '')}`;
