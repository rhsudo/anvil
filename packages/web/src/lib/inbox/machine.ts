// The Inbox's machine: what is open, the call on its way, and what the reader has typed. The live lists are not here (they
// are the server's: ../inbox.svelte.ts), and neither is any rule about a thread: the machine only holds what the reader
// does in steps, so that nothing typed is lost. Pure, so it is tested without a browser.
import { ConnectError } from '@connectrpc/connect';
import { assign, fromPromise, setup, type SnapshotFrom } from 'xstate';

const KINDS = ['nothing', 'ci', 'step', 'proposal', 'new', 'thread'] as const;

/** What is open, by its id: a thread's, a proposal's session, `<goal id> <step id>`, or a red CI card's. */
export interface Open {
	kind: (typeof KINDS)[number];
	id: string;
}

/** What the address opens: the one reader of it, for the page and for the phone's frame. */
export function openOf(query: Pick<URLSearchParams, 'get' | 'has'>): Open {
	const kind = KINDS.find((k) => (k === 'new' ? query.has(k) : query.get(k))) ?? 'nothing';
	return { kind, id: query.get(kind) ?? '' };
}

export interface Draft {
	/** A new message's repository and subject. */
	repo: string;
	subject: string;
	body: string;
	/** The sessions it tags. */
	tags: string[];
	/** What the reader checked, for a step. */
	note: string;
}

type Event =
	/** `tags`: a thread's own tag, the session that started it. */
	| { type: 'OPEN'; open: Open; tags: string[] }
	| { type: 'WRITE'; draft: Partial<Draft> }
	/** One at a time: the buttons wait meanwhile. `then`: the draft once it is done, but for what was typed since. */
	| { type: 'CALL'; call: () => Promise<unknown>; then?: Partial<Draft> };

interface Context {
	id: string;
	/** What is open, as `drafts` knows it. */
	key: string;
	/** One per thing opened: a text stays with what it was written for. */
	drafts: Record<string, Draft>;
	error: string;
	call: () => Promise<unknown>;
	then: Partial<Draft>;
	/** Where the call was made, and the draft as it took it: it ends there, wherever the reader is by then. */
	from: string;
	taken: Draft;
}

const EMPTY: Draft = { repo: '', subject: '', body: '', tags: [], note: '' };
const keyOf = ({ kind, id }: Open) => `${kind} ${id}`;

/** What the reader has typed for what is open. */
export const draftOf = ({ drafts, key }: Pick<Context, 'drafts' | 'key'>) => drafts[key] ?? EMPTY;

/** The call's draft with what `then` says, except where the reader typed since the call took it. */
function settled({ drafts, from, taken, then }: Context): Draft {
	const draft = drafts[from] ?? EMPTY;
	const untouched = Object.entries(then).filter(([field]) => draft[field as keyof Draft] === taken[field as keyof Draft]);
	return { ...draft, ...Object.fromEntries(untouched) };
}

export const inboxMachine = setup({
	types: { context: {} as Context, events: {} as Event, input: undefined as { drafts?: Context['drafts'] } | undefined },
	actors: { call: fromPromise(({ input }: { input: () => Promise<unknown> }) => input()) }
}).createMachine({
	id: 'inbox',
	type: 'parallel',
	context: ({ input }) => ({ id: '', key: '', drafts: input?.drafts ?? {}, error: '', call: () => Promise.resolve(), then: {}, from: '', taken: EMPTY }),
	on: { WRITE: { actions: assign({ drafts: ({ context, event }) => ({ ...context.drafts, [context.key]: { ...draftOf(context), ...event.draft } }) }) } },
	states: {
		open: {
			initial: 'nothing',
			states: Object.fromEntries(KINDS.map((kind) => [kind, {}])) as Record<Open['kind'], object>,
			on: {
				OPEN: KINDS.map((kind) => ({
					guard: ({ event }) => event.open.kind === kind,
					target: `.${kind}` as const,
					actions: assign(({ context, event }) => {
						const key = keyOf(event.open);
						const draft = draftOf({ drafts: context.drafts, key });
						// A half-written text comes back with the tags it had.
						return { id: event.open.id, key, drafts: { ...context.drafts, [key]: draft.body ? draft : { ...draft, tags: event.tags } } };
					})
				}))
			}
		},
		call: {
			initial: 'idle',
			states: {
				idle: { on: { CALL: 'calling' } },
				calling: {
					entry: assign(({ context, event }) => (event.type === 'CALL' ? { call: event.call, then: event.then ?? {}, from: context.key, taken: draftOf(context) } : {})),
					invoke: {
						src: 'call',
						input: ({ context }) => context.call,
						onDone: { target: 'idle', actions: assign({ drafts: ({ context }) => ({ ...context.drafts, [context.from]: settled(context) }) }) },
						onError: { target: 'failed', actions: assign({ error: ({ event }) => ConnectError.from(event.error).rawMessage }) }
					}
				},
				/** With its reason, until the next call. The draft is as it was. */
				failed: { on: { CALL: 'calling' } }
			}
		}
	}
});

type At = SnapshotFrom<typeof inboxMachine>;

/** Why the last call failed: on what it was made from, or with nothing open, never on another thread. */
export const errorOf = (at: At) => (at.matches({ call: 'failed' }) && (at.context.from === at.context.key || at.value.open === 'nothing') ? at.context.error : '');
