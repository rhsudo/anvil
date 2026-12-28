import { ConnectError } from '@connectrpc/connect';
import { goal } from '../api.ts';
import { assistant } from '#lib/mode.svelte.ts';
import { sessions, startOf } from '../terminals.svelte.ts';
import { actionsOf } from './actions.ts';

/** The phone's text in a terminal, px: kept on the device. */
const TEXT_SIZE = 'anvil.terminal.textSize';
export const TEXT_SIZES = { least: 9, normal: 13, most: 22 };

/** A session's page: the session, what it offers, and what a refused action said. Create it as the page starts. */
export class SessionPage {
	readonly id = $derived.by(() => this.#id());
	readonly #found = $derived.by(() => sessions.list.find((x) => x.id === this.id));
	/** Pair and Quiet modes hide a Claude Code or pi session (kept, and back in Assistant mode); a shell shows as ever. */
	readonly hidden = $derived(!assistant() && !!this.#found && this.#found.kind !== 'shell');
	readonly s = $derived(this.hidden ? undefined : this.#found);
	readonly does = $derived<Partial<ReturnType<typeof actionsOf>>>(this.s ? actionsOf(this.s) : {});
	/** Its goal, for the link: a group session carries its own; a setup's is asked for. */
	readonly goalId = $derived.by(() => this.s?.goalId || this.#setupGoal);
	#setupGoal = $state('');
	error = $state('');
	/** The goal's next group waits its turn in the work queue. */
	readonly queued = $derived.by(() => !!this.s && !!startOf(this.s)?.queued);
	/** No group of its goal has run yet. */
	readonly fresh = $derived.by(() => !!this.s && startOf(this.s)?.state === 'not_started');
	textSize = $state(Number(globalThis.localStorage?.getItem(TEXT_SIZE)) || TEXT_SIZES.normal);
	readonly #id: () => string;

	constructor(id: () => string) {
		this.#id = id;
		$effect(() => {
			this.#setupGoal = '';
			if (this.s?.purpose !== 'work') return;
			const session = this.id;
			void goal.listGoals({}).then((r) => (this.#setupGoal = r.goals.find((g) => g.sessionId === session)?.id ?? ''));
		});
	}

	resizeText(by: number) {
		this.textSize = Math.min(TEXT_SIZES.most, Math.max(TEXT_SIZES.least, this.textSize + by));
		localStorage.setItem(TEXT_SIZE, String(this.textSize));
	}

	act = async (call: () => Promise<unknown>) => {
		this.error = '';
		try {
			await call();
		} catch (e) {
			this.error = ConnectError.from(e).rawMessage;
		}
	};
}
