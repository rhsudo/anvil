// A chat with pi as it runs: its turns as they stream, the reader's messages on their way, and Stop. ChatView draws it on
// a computer, PhoneChat on a phone.
import { onMount } from 'svelte';
import { ConnectError } from '@connectrpc/connect';
import { agent } from './api.ts';
import { apply, fromHistory, type Chat } from './chat.svelte.ts';
import { draftFor, keepDraft } from './drafts.ts';
import { onReturn } from './onReturn.ts';
import { startRequest } from './optimistic.ts';
import { perFrame } from './perFrame.ts';
import type { ChatEvent } from '../client/anvil/v1/agent_pb.ts';

export interface ChatOptions {
	chatId: string;
	/** Reopen the saved session (pi has ended) with it before reading. */
	model?: string;
	/** A caller that owns the chat (Pair) sends and stops through its own service; while pi answers there is no steer or
	 * follow-up then, only Stop. False: it wasn't sent, and the caller says why. */
	onsend?: (text: string) => Promise<boolean>;
	onstop?: () => Promise<void>;
	/** Told each time pi starts or ends a reply. */
	onrunning?: (running: boolean) => void;
	/** The caller's id of the last answer that ended well: a chat without it a moment later lost it, and is read again. */
	answered?: string;
}

const REWATCH_TRIES = 5;
const REWATCH_MS = 300;
/** The chat's own stream says the end at about the same time: a healthy one has by then. */
const LOST_MS = 1000;

/** One chat: create it as its component starts. */
export class ChatRun {
	chat = $state<Chat>();
	watchError = $state('');
	stopError = $state('');
	/** Unsent text, kept per chat: a remount (the console's layout changes when a session starts) has it again. */
	draft = $state('');
	/** Messages on their way to pi, one request machine each; a failed one shows why, then goes. */
	sending = $state<{ id: number; text: string; state: 'pending' | 'failed'; error: string }[]>([]);
	readonly running = $derived(this.chat?.running ?? false);
	readonly #options: () => ChatOptions;
	readonly #answered = $derived.by(() => this.#options().answered);
	#next = 0;
	#unwatch = () => {};

	constructor(options: () => ChatOptions) {
		this.#options = options;
		const name = `chat.${options().chatId}`;
		this.draft = draftFor(name);
		$effect(() => keepDraft(name, this.draft));
		$effect(() => this.#options().onrunning?.(this.running));
		$effect(() => {
			// Once per answer: only its id is tracked.
			if (!this.#answered) return;
			const look = setTimeout(() => this.#lost && this.watch(), LOST_MS);
			return () => clearTimeout(look);
		});
		onMount(() => {
			this.watch();
			const back = onReturn(() => this.watchError && this.watch());
			return () => {
				back();
				this.#unwatch();
			};
		});
	}

	/** It says it still runs, stopped watching, or ends without an answer. */
	get #lost() {
		return !!this.watchError || (!!this.chat && (this.running || !this.chat.turns.at(-1)?.html));
	}

	watch = () => {
		this.#unwatch();
		this.watchError = '';
		const { chatId, model } = this.#options();
		const abort = new AbortController();
		const take = (events: ChatEvent[]) => events.forEach((e) => this.chat && apply(this.chat, e));
		const text = perFrame(take);
		this.#unwatch = () => {
			abort.abort();
			text.drop();
		};
		void (async () => {
			// The stream ends cleanly when the server reopens the chat (a new pi on the same id): watch again, and only
			// after a few failed tries in a row say so, so a reply on the new pi still shows.
			let failures = 0;
			while (!abort.signal.aborted) {
				try {
					if (model) await agent.openChat({ chatId, model, thinking: '' });
					for await (const r of agent.watchChat({ chatId }, { signal: abort.signal })) {
						if (abort.signal.aborted) return;
						failures = 0;
						if (!r.event) {
							// The history has what still waits from the stream before.
							text.drop();
							this.chat = fromHistory(r.history, r.running);
						} else if (r.event.kind.case === 'textDelta' || r.event.kind.case === 'thinkingDelta') text.push(r.event);
						else {
							// Not held for a frame, which a hidden page has none of: Pair acts on a reply's end.
							text.flush();
							take([r.event]);
						}
					}
				} catch (e) {
					if (abort.signal.aborted) return;
					if (++failures >= REWATCH_TRIES) {
						this.watchError = ConnectError.from(e).rawMessage;
						return;
					}
				}
				await new Promise((r) => setTimeout(r, REWATCH_MS));
			}
		})();
	};

	send = (followUp = false) => {
		const { chatId, onsend } = this.#options();
		const text = this.draft.trim();
		// A caller's own send has no steer or follow-up: the message waits in the box until pi finishes.
		if (!text || (onsend && this.running)) return;
		this.draft = '';
		const id = this.#next++;
		this.sending.push({ id, text, state: 'pending', error: '' });
		startRequest(
			async () => {
				if (!onsend) return agent.send({ chatId, text, followUp });
				if (!(await onsend(text))) this.draft ||= text;
			},
			(state, error) => {
				const s = this.sending.find((m) => m.id === id);
				if (s) Object.assign(s, { state, error });
			},
			() => (this.sending = this.sending.filter((m) => m.id !== id))
		);
	};

	stop = async () => {
		const { chatId, onstop } = this.#options();
		this.stopError = '';
		try {
			await (onstop ? onstop() : agent.stop({ chatId }));
		} catch (e) {
			this.stopError = ConnectError.from(e).rawMessage;
		}
	};
}
