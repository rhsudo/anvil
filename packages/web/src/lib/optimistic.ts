// One XState machine per optimistic action (star, mute, snooze). The row shows the expected value while the
// request runs; the machine settles when a server snapshot reflects it, or reverts when the request fails.
// It never decides a domain result: where a PR goes after an action is whatever the next snapshot says.
import { assign, createActor, fromPromise, setup } from 'xstate';
import { ConnectError } from '@connectrpc/connect';
import type { QueueSnapshot } from '../client/anvil/v1/queue_pb.ts';

export type Field = 'starred' | 'muted' | 'snoozed';
export interface Expectation {
	url: string;
	field: Field;
	value: boolean;
}

/** Whether a snapshot already shows the expected value. */
export function reflected(s: QueueSnapshot, e: Expectation): boolean {
	const shown =
		e.field === 'starred'
			? s.rows.some((r) => r.member?.url === e.url && r.starred)
			: (e.field === 'muted' ? s.muted : s.snoozed).some((p) => p.member?.url === e.url);
	return shown === e.value;
}

export const optimisticMachine = setup({
	types: {
		context: {} as { expect: Expectation; call: () => Promise<unknown>; error: string },
		input: {} as { expect: Expectation; call: () => Promise<unknown> },
		events: {} as { type: 'SNAPSHOT'; snapshot: QueueSnapshot }
	},
	actors: { send: fromPromise(({ input }: { input: () => Promise<unknown> }) => input()) },
	guards: {
		reflected: ({ context, event }) => reflected(event.snapshot, context.expect)
	}
}).createMachine({
	id: 'optimistic',
	context: ({ input }) => ({ ...input, error: '' }),
	initial: 'pending',
	states: {
		pending: {
			invoke: {
				src: 'send',
				input: ({ context }) => context.call,
				onDone: 'sent',
				onError: {
					target: 'failed',
					actions: assign({ error: ({ event }) => ConnectError.from(event.error).rawMessage })
				}
			}
		},
		// The server accepted it; wait for the snapshot that shows it. A snapshot never arrives only if the stream
		// broke, so give up showing the expectation after a while and let the next snapshot decide.
		sent: {
			on: { SNAPSHOT: { guard: 'reflected', target: 'confirmed' } },
			after: { 10_000: 'confirmed' }
		},
		confirmed: { type: 'final' },
		failed: { after: { 6_000: 'confirmed' } }
	}
});

export interface Pending {
	id: number;
	expect: Expectation;
	state: 'pending' | 'sent' | 'failed';
	error: string;
	send: (snapshot: QueueSnapshot) => void;
}

let nextId = 0;

/** Starts one action. `update` is called whenever its state changes, `done` once it settles. */
export function startOptimistic(
	expect: Expectation,
	call: () => Promise<unknown>,
	update: (p: Pending) => void,
	done: (id: number) => void
): Pending {
	const actor = createActor(optimisticMachine, { input: { expect, call } });
	const id = nextId++;
	const pending: Pending = {
		id,
		expect,
		state: 'pending',
		error: '',
		send: (snapshot) => actor.send({ type: 'SNAPSHOT', snapshot })
	};
	actor.subscribe((s) => {
		if (s.status === 'done') return done(id);
		update({ ...pending, state: s.value as Pending['state'], error: s.context.error });
	});
	actor.start();
	return pending;
}

/**
 * An optimistic action whose own response is the server's answer (Viewed ticks): shown as expected while the request
 * runs, then the response replaces it, or it reverts when the request fails.
 */
export const requestMachine = setup({
	types: {
		context: {} as { call: () => Promise<unknown>; error: string },
		input: {} as { call: () => Promise<unknown> }
	},
	actors: { send: fromPromise(({ input }: { input: () => Promise<unknown> }) => input()) }
}).createMachine({
	id: 'request',
	context: ({ input }) => ({ ...input, error: '' }),
	initial: 'pending',
	states: {
		pending: {
			invoke: {
				src: 'send',
				input: ({ context }) => context.call,
				onDone: 'confirmed',
				onError: {
					target: 'failed',
					actions: assign({ error: ({ event }) => ConnectError.from(event.error).rawMessage })
				}
			}
		},
		confirmed: { type: 'final' },
		failed: { after: { 6_000: 'confirmed' } }
	}
});

/** Starts one request action. `update` gets its state while it runs or has failed; `done` once it settles. */
export function startRequest(
	call: () => Promise<unknown>,
	update: (state: 'pending' | 'failed', error: string) => void,
	done: () => void
) {
	const actor = createActor(requestMachine, { input: { call } });
	actor.subscribe((s) => (s.status === 'done' ? done() : update(s.value as 'pending' | 'failed', s.context.error)));
	actor.start();
}
