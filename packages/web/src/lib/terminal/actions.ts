// What a session offers and says, by its state: the session's page (both layouts) and the console draw it.
import { goal, terminal, work } from '../api.ts';
import { isLive } from '../consoleLayout.ts';
import { kindLabel, startOf } from '../terminals.svelte.ts';
import type { TerminalSession } from '../../client/anvil/v1/terminal_pb.ts';

const when = <T>(offered: boolean, call: T) => (offered ? call : undefined);

/** Each action the session offers now, with its call; one it doesn't offer is undefined. */
export function actionsOf(s: TerminalSession) {
	const { id } = s;
	const live = isLive(s);
	if (!s.state)
		return {
			stop: when(s.running, () => terminal.stopTerminal({ id })),
			resume: when(s.resumable, () => terminal.resumeTerminal({ id }))
		};
	const close = when(s.canClose, () => terminal.closeSession({ id }));
	if (s.purpose === 'review' || s.purpose === 'council') return { stop: when(live, () => terminal.cancelSession({ id })), close };
	const start = startOf(s);
	return {
		/** Its goal's next group, in this session; queued, the queue starts it. */
		start: start && !start.queued ? () => goal.startGroup({ goalId: start.goalId, n: start.n, kind: s.kind, model: undefined }) : undefined,
		queue: start && !start.queued ? () => work.addWork({ issueId: start.issueId, laneId: start.laneId }) : undefined,
		pause: when(s.state === 'running', () => terminal.pauseSession({ id })),
		restart: when(s.state === 'running', () => terminal.restartSession({ id })),
		resume: when(s.state === 'paused' || s.state === 'awaiting' || s.resumable, () => terminal.resumeSession({ id })),
		/** Anvil types one line into the session when its group's CI, AI review or PR changes. */
		updates: when(s.purpose === 'repo', (on: boolean) => terminal.setSessionNotify({ id, on })),
		/** `group`: the one the reader was asked about (0: none). Anvil refuses it when another runs by then. */
		cancel: when(live, (group: number) => terminal.cancelSession({ id, group })),
		close
	};
}

/** What Cancel asks first: it drops the group the session builds, or leaves a goal that can start. Undefined: it asks nothing. */
export function cancelQuestion(s: TerminalSession) {
	if (s.group)
		return {
			group: s.group,
			title: `Cancel group ${s.group}?`,
			says: "This drops the group's work:",
			drops: [
				'every commit and uncommitted change made since it started',
				`its ticked steps (${s.steps.filter((x) => x.doneMs).length} of ${s.steps.length})`,
				'the worktree, its branch, its pull request and this session, unless an earlier group shares the worktree'
			],
			note: 'Anvil saves the work as a patch first. To restart the CLI and keep the work, use Restart.',
			keep: 'Keep group',
			go: `Cancel group ${s.group}`
		};
	if (startOf(s))
		return {
			group: 0,
			title: 'Cancel this session?',
			says: "This session ends. Its goal, the goal's plan and its place in the work queue stay.",
			drops: [],
			note: 'Starting the goal later makes a new session, without this conversation, unless you Resume this one first.',
			keep: 'Keep session',
			go: 'Cancel session'
		};
}

const RESTS: Record<string, string> = { closed: 'Closed', cancelled: 'Cancelled', paused: 'Paused', awaiting: 'At rest since' };
/** Why a session that isn't running shows no live terminal, over its last screen (it has none before its turn). */
export const restText = (s: TerminalSession) =>
	s.state === 'waiting' ? 'It starts at its turn.' : `${RESTS[s.state] ?? 'Ended'} ${new Date(s.endedAt).toLocaleString()}${s.exitCode ? ` (exit ${s.exitCode})` : ''}. Its last screen:`;

export const crashText = (s: TerminalSession) =>
	`${kindLabel(s.kind)} keeps exiting${s.exitCode ? ` (exit ${s.exitCode})` : ''}; Anvil keeps restarting it. Check its command in Settings › Terminals, or Cancel it.`;
