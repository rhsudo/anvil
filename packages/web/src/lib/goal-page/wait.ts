// The one thing a goal waits for, with its words and its button: the first there is of what Anvil says, in the order the
// reader is asked. It decides nothing; the words are Anvil's.

/** What of a goal can wait, as Anvil sent it. */
export interface Asks {
	/** A proposal to decide. */
	card?: { title: string };
	/** A step a session stopped on. */
	step?: { stepId: string; text: string };
	/** The inbox thread it waits on. */
	thread?: { id: string; subject: string };
	/** The group that can start now. */
	next?: { n: number; of: number; title: string; verb: string };
	/** The phase that is the reader's turn, or where it stopped. */
	turn?: { line: string; prUrl: string; sessionId: string };
	/** A session whose model is silent, and since when. */
	stall?: { words: string; sessionId: string };
	/** It is over. */
	over?: { done: boolean; continues: boolean; reason: string };
	/** What it is doing, in one line. */
	says: string;
}

export interface Wait {
	kind: 'card' | 'step' | 'thread' | 'start' | 'merge' | 'session' | 'turn' | 'end' | 'doing';
	head: string;
	words: string;
	/** Its button's words; none when there is nothing to tap. */
	act?: string;
	/** What the button opens: the thread, the pull request or the session. */
	to?: string;
}

export function waitOf({ card, step, thread, next, turn, stall, over, says }: Asks): Wait {
	const yours = 'Waits on you';
	if (card) return { kind: 'card', head: yours, words: card.title, act: 'Read it' };
	if (step) return { kind: 'step', head: yours, words: `Check step ${step.stepId}: ${step.text}`, act: 'Check it' };
	if (thread) return { kind: 'thread', head: yours, words: thread.subject, act: 'Answer it', to: thread.id };
	if (next) return { kind: 'start', head: `Next · group ${next.n} of ${next.of}`, words: next.title, act: `${next.verb} goal` };
	if (turn?.prUrl) return { kind: 'merge', head: yours, words: turn.line, act: 'Open the pull request', to: turn.prUrl };
	if (stall) return { kind: 'session', head: 'Stalled', words: stall.words, act: 'Open its session', to: stall.sessionId };
	if (turn?.sessionId) return { kind: 'session', head: yours, words: turn.line, act: 'Open its session', to: turn.sessionId };
	if (over) return { kind: 'end', head: over.done ? 'Done' : 'Ended here', words: over.reason || (over.done ? 'Every group is in.' : says), act: over.continues ? 'Continue as new goal' : undefined };
	if (turn) return { kind: 'turn', head: yours, words: turn.line };
	return { kind: 'doing', head: 'Nothing waits on you', words: says };
}
