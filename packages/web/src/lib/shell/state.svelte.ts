// What the frame around every page knows, once for both layouts (routes/+layout.svelte draws the desktop's): how many
// things wait in the inbox, the AI that runs, the mode's switch and whether Anvil's server answers. What the reader may
// see follows the mode here, so the layouts can't differ on it.
import { createSubscriber } from 'svelte/reactivity';
import { aiSessions, type Stop } from '#lib/aiSessions.ts';
import { agent, aiReview, guide, pair, queue, settings, terminal } from '#lib/api.ts';
import { unreachable } from '#lib/health.ts';
import { server } from '#lib/health.svelte.ts';
import { inboxList } from '#lib/inbox.svelte.ts';
import { proposals } from '#lib/issues.svelte.ts';
import { assistant, mode, pairAvailable, setMode } from '#lib/mode.svelte.ts';
import { modelRuns } from '#lib/modelRuns.ts';
import { modelQueue } from '#lib/modelQueue.svelte.ts';
import { sessionName, sessions } from '#lib/terminals.svelte.ts';
import type { QueueCall } from '../../client/anvil/v1/agent_pb.ts';
import { Mode, type ModeItem } from '../../client/anvil/v1/settings_pb.ts';

/** Everything that waits for the reader in the inbox: threads, proposals, manual steps and red CI. Pair and Quiet modes
 * hide proposals and manual steps, so they don't count there. */
export const inboxWaiting = () => inboxList.waiting + (assistant() ? proposals.list.length + inboxList.steps.length : 0) + inboxList.ci.length;

/** Whether Anvil's server answers, in a word. */
export const serverWord = () => (server.failed ? 'down' : unreachable(server) ? 'unreachable' : 'ok');

const clock = createSubscriber((update) => {
	const tick = setInterval(update, 15_000);
	return () => clearInterval(tick);
});

/** Every running AI session: what it is, how long it has run, and how it stops (invariant 6). */
export function runningSessions() {
	clock();
	return aiSessions(sessions.list, Date.now());
}

const stopping: Record<Stop, (id: string) => Promise<unknown>> = {
	pause: (id) => terminal.pauseSession({ id }),
	stop: (id) => terminal.stopTerminal({ id })
};
export const stopSession = (how: Stop, id: string) => stopping[how](id);

/** One thing the AI does, as the phone lists it. */
export interface AiRun {
	key: string;
	name: string;
	/** How long it has run; Anvil doesn't know it for a model's call. */
	elapsed?: string;
	/** Its turn hasn't come. */
	waiting: boolean;
	/** Missing: it can't be stopped from here (a session between restarts). */
	stop?: () => Promise<unknown>;
}

/** The Stop each kind of call has on its own page. */
function stopCall({ kind, pr, chatId, repo }: QueueCall): (() => Promise<unknown>) | undefined {
	switch (kind) {
		case 'chat':
			return () => agent.stop({ chatId });
		case 'guide':
			return () => guide.cancel({ pr });
		case 'review':
			return () => aiReview.cancelAiReview({ pr });
		case 'briefing':
			return () => queue.cancelBriefing({});
		case 'overview':
			return () => queue.cancelOverviewBriefing({});
		case 'pair':
			return () => pair.stopPair({ path: repo });
	}
}

/** All the AI that runs, or waits its turn, that the mode shows: the sessions, then the model's calls. */
export function aiRuns(): AiRun[] {
	const shown = (calls: QueueCall[]) => calls.filter((c) => assistant() || (pairAvailable() && c.kind === 'pair'));
	return [
		...(assistant() ? runningSessions() : []).map(({ s, elapsed, stop }) => ({
			key: s.id,
			name: sessionName(s),
			elapsed,
			waiting: false,
			stop: stop && (() => stopSession(stop, s.id))
		})),
		...modelRuns(shown(modelQueue.running), shown(modelQueue.waiting)).map(({ key, call, waiting }) => ({
			key,
			// The queue names both briefings alike.
			name: call.kind === 'overview' ? "The Overview's briefing" : call.label,
			waiting,
			stop: stopCall(call)
		}))
	];
}

/** Whether the model queue shows: outside Assistant mode, only when a Pair answer is in it. */
export const modelRunsShow = () => assistant() || (pairAvailable() && [...modelQueue.running, ...modelQueue.waiting].some((c) => c.kind === 'pair'));

export const MODES = [
	{ mode: Mode.ASSISTANT, name: 'Assistant', hint: 'Every AI surface' },
	{ mode: Mode.PAIR, name: 'Pair', hint: 'Only Pair; other AI hidden' },
	{ mode: Mode.QUIET, name: 'Quiet', hint: 'No AI starts or shows' }
];

/** The mode's switch: the question it asks first (ModeQuestion.svelte), and why the last switch failed. */
export const modeSwitch = $state({ ask: null as { target: Mode; pause: ModeItem[]; stop: ModeItem[] } | null, open: false, error: '' });

async function switching(run: () => Promise<void>) {
	modeSwitch.error = '';
	try {
		await run();
	} catch (e) {
		modeSwitch.error = (e as Error).message;
	}
}

/** Choosing Pair or Quiet with AI running asks first, listing what pauses and what stops (the server's preview); with
 * nothing running, and choosing Assistant, it switches at once. */
export const chooseMode = (target: Mode) =>
	switching(async () => {
		if (target === mode.current) return;
		if (target === Mode.ASSISTANT) return setMode(Mode.ASSISTANT);
		const r = await settings.previewMode({ mode: target });
		if (!r.pause.length && !r.stop.length) return setMode(target);
		modeSwitch.ask = { target, pause: r.pause, stop: r.stop };
		modeSwitch.open = true;
	});

/** The reader agreed to what the question listed. */
export const confirmMode = () =>
	switching(async () => {
		const target = modeSwitch.ask?.target;
		modeSwitch.open = false;
		if (target !== undefined) await setMode(target);
	});
