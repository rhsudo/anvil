// One setting (or one set that is saved together) as the reader changes it: what is typed, what is stored, and its save.
// It never decides whether a value is good: the server's answer does.
import { ConnectError } from '@connectrpc/connect';
import { assign, fromPromise, setup } from 'xstate';

/** The server's answer to one change. `elsewhere`: others changed it meanwhile, to `value`, and nothing was saved. */
export type Answer = { kind: 'saved' | 'elsewhere'; value: unknown } | { kind: 'refused'; why: string };
/** Sends a value, with the one it replaces. */
export type Send = (value: unknown, was: unknown) => Promise<Answer>;

interface Context {
	stored: unknown;
	value: unknown;
	sent: unknown;
	/** Committed again while its save ran. */
	again: boolean;
	error: string;
	/** A switch or a pick, which shows what is stored again when it is refused; typed text stays as typed. */
	picked: boolean;
	send: Send;
}

/** Settings are plain values, always built in one order. */
export const same = (a: unknown, b: unknown) => JSON.stringify(a) === JSON.stringify(b);

export const settingMachine = setup({
	types: {
		context: {} as Context,
		input: {} as { value: unknown; picked: boolean; send: Send },
		events: {} as { type: 'LOAD' | 'EDIT'; value: unknown } | { type: 'COMMIT' | 'RESET' }
	},
	actors: { send: fromPromise(({ input }: { input: Pick<Context, 'send' | 'sent' | 'stored'> }) => input.send(input.sent, input.stored)) }
}).createMachine({
	id: 'setting',
	context: ({ input }) => ({ stored: input.value, value: input.value, sent: input.value, again: false, error: '', picked: input.picked, send: input.send }),
	initial: 'rest',
	on: {
		LOAD: { actions: assign({ stored: ({ event }) => event.value, value: ({ event }) => event.value }) },
		EDIT: { actions: assign({ value: ({ event }) => event.value }) },
		RESET: { target: '.rest', actions: assign({ value: ({ context }) => context.stored, error: '' }) },
		COMMIT: [
			{ guard: ({ context }) => !same(context.value, context.stored), target: '.saving' },
			{ target: '.rest', actions: assign({ error: '' }) }
		]
	},
	states: {
		rest: {},
		saving: {
			entry: assign({ sent: ({ context }) => context.value, again: false, error: '' }),
			on: { COMMIT: { actions: assign({ again: true }) }, RESET: {} },
			invoke: {
				src: 'send',
				input: ({ context }) => context,
				onDone: [
					{
						guard: ({ event }) => event.output.kind === 'elsewhere',
						target: 'elsewhere',
						actions: assign(({ event }) => (event.output.kind === 'refused' ? {} : { stored: event.output.value, value: event.output.value }))
					},
					{
						guard: ({ context }) => context.again && !same(context.value, context.sent),
						target: 'saving',
						reenter: true,
						actions: assign(({ event }) => (event.output.kind === 'refused' ? {} : { stored: event.output.value }))
					},
					{
						guard: ({ event }) => event.output.kind === 'refused',
						target: 'refused',
						actions: assign(({ context, event }) => ({
							error: event.output.kind === 'refused' ? event.output.why : '',
							value: context.picked ? context.stored : context.value
						}))
					},
					{
						target: 'saved',
						// As the server keeps it (trimmed, a default filled in), unless the reader types on.
						actions: assign(({ context, event }) =>
							event.output.kind === 'refused' ? {} : { stored: event.output.value, value: same(context.value, context.sent) ? event.output.value : context.value }
						)
					}
				],
				onError: {
					target: 'refused',
					actions: assign(({ context, event }) => ({
						error: ConnectError.from(event.error).rawMessage,
						value: context.picked ? context.stored : context.value
					}))
				}
			}
		},
		/** Said beside the field for a moment. */
		saved: { after: { 4_000: 'rest' } },
		refused: {},
		elsewhere: {}
	}
});
