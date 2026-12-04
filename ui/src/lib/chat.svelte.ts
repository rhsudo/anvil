// A chat's projection: the turns as pi's own record and events built them, never decided by the page. One XState
// machine per message sent (the shared request machine): it shows as sending until pi accepts it, then pi's events
// show where pi took it in.
import type { ChatEvent, Turn as SavedTurn } from '../client/anvil/v1/agent_pb.ts';

export interface Tool {
	id: string;
	name: string;
	args: string;
	result?: string;
	isError?: boolean;
}
export type ReplyState = 'streaming' | 'done' | 'stopped' | 'failed';
export interface Turn {
	role: 'user' | 'assistant';
	/** Streaming text, until a finished block moves into `html`. */
	text: string;
	html: string;
	thinking: string;
	tools: Tool[];
	state: ReplyState;
	error: string;
}
export interface Chat {
	turns: Turn[];
	running: boolean;
	queue: { steering: string[]; followUp: string[] };
	/** Waiting for the model queue (G8): how many calls run first; undefined once pi starts. */
	waiting?: number;
}

const turn = (role: Turn['role'], state: ReplyState, text = ''): Turn => ({ role, text, html: '', thinking: '', tools: [], state, error: '' });

/** The chat as pi recorded it. */
export function fromHistory(history: SavedTurn[], running: boolean): Chat {
	const turns = history.map((t): Turn => ({
		...turn(t.user ? 'user' : 'assistant', t.error ? 'failed' : 'done', t.user ? t.text : ''),
		html: t.html,
		thinking: t.thinking,
		error: t.error,
		tools: t.tools.map((x) => ({ id: x.id, name: x.name, args: x.argsJson, result: x.done ? x.result : undefined, isError: x.isError }))
	}));
	// A reply still running continues in its own turn.
	if (running) turns.push(turn('assistant', 'streaming'));
	return { turns, running, queue: { steering: [], followUp: [] } };
}

/** The step being written, even when its tool calls have all returned: results and the end land on it. */
function current(chat: Chat): Turn {
	const last = chat.turns[chat.turns.length - 1];
	return last?.role === 'assistant' && last.state === 'streaming' ? last : reply(chat);
}

/** The reply being written: the last turn if it is one, else a new one. Once its tool calls have all returned, pi's
 * next output is its next step, a turn of its own (as `transcript` saves them), so a long run reads in order. */
function reply(chat: Chat): Turn {
	const last = chat.turns[chat.turns.length - 1];
	const stepDone = !!last?.tools.length && last.tools.every((t) => t.result !== undefined);
	if (last?.role === 'assistant' && last.state === 'streaming' && !stepDone) return last;
	if (last?.role === 'assistant' && last.state === 'streaming') last.state = 'done';
	chat.turns.push(turn('assistant', 'streaming'));
	return chat.turns[chat.turns.length - 1];
}

/** Applies one of pi's events. */
export function apply(chat: Chat, event: ChatEvent | undefined) {
	const k = event?.kind;
	switch (k?.case) {
		case 'waiting':
			chat.waiting = k.value.ahead;
			break;
		case 'started':
			chat.running = true;
			chat.waiting = undefined;
			break;
		case 'userMessage': {
			// pi took a message in: the reply so far ends there (an empty one goes), and a new one starts.
			const last = chat.turns[chat.turns.length - 1];
			if (last?.role === 'assistant' && last.state === 'streaming') {
				if (!last.text && !last.html && !last.thinking && !last.tools.length) chat.turns.pop();
				else last.state = 'done';
			}
			chat.turns.push(turn('user', 'done', k.value));
			chat.turns.push(turn('assistant', 'streaming'));
			break;
		}
		case 'queue':
			chat.queue = { steering: k.value.steering, followUp: k.value.followUp };
			break;
		case 'textDelta':
			reply(chat).text += k.value;
			break;
		case 'thinkingDelta':
			reply(chat).thinking += k.value;
			break;
		case 'textDone': {
			// A reply can have several text blocks; each finished one is shown rendered.
			const r = reply(chat);
			r.html += k.value.html;
			r.text = '';
			break;
		}
		case 'toolCall':
			reply(chat).tools.push({ id: k.value.id, name: k.value.name, args: k.value.argsJson });
			break;
		case 'toolResult': {
			const tool = current(chat).tools.find((t) => t.id === k.value.id);
			if (tool) Object.assign(tool, { result: k.value.text, isError: k.value.isError });
			break;
		}
		case 'finished':
			current(chat).state = k.value.stopped ? 'stopped' : 'done';
			chat.running = false;
			chat.waiting = undefined;
			chat.queue = { steering: [], followUp: [] };
			break;
		case 'error': {
			const r = current(chat);
			r.state = 'failed';
			r.error = k.value.message;
			chat.running = false;
			chat.waiting = undefined;
			break;
		}
	}
}
