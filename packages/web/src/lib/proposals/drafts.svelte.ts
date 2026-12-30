// What the reader typed for each proposal, one per proposal, so that it outlives the panel that shows it: a
// change of layout, or a look at another page. A newer proposal starts clean, and a decided one's draft is dropped.
import { startRequest } from '../optimistic.ts';
import { proposals } from '../issues.svelte.ts';
import { shown } from '../shown.svelte.ts';
import { keepTyped, takeTyped } from '../signIn.ts';
import type { Proposal } from '../../client/anvil/v1/issue_pb.ts';

/** A proposal, told from every other: its number counts one kind of one goal, but a session waits on one at a time. */
export const keyOf = (p: Proposal) => `${p.sessionId}/${p.at}`;

const drafts: Record<string, object> = takeTyped('proposals') ?? {};
keepTyped('proposals', () => drafts);

/** A proposal's form, one per proposal: its draft, and the decision on its way. Each kind adds what it decides. */
export abstract class Form<Draft extends object> {
	readonly draft: Draft;
	readonly #key: string;
	busy = $state(false);
	error = $state('');

	constructor(proposal: Proposal, blank: Draft) {
		this.#key = keyOf(proposal);
		// One already open elsewhere is the same one: a $state of a $state is itself.
		const draft = $state(drafts[this.#key] ?? blank);
		this.draft = (drafts[this.#key] = draft) as Draft;
	}

	/** Ends when it is refused, or decided and off the list. */
	protected async decide(call: () => Promise<unknown>) {
		if (this.busy) return;
		this.error = '';
		await new Promise<void>((done) =>
			startRequest(
				async () => {
					await call();
					delete drafts[this.#key];
					await shown(() => !proposals.list.some((p) => keyOf(p) === this.#key));
				},
				(state, error) => {
					this.busy = state === 'pending';
					this.error = error;
					if (state === 'failed') done();
				},
				() => {
					this.busy = false;
					done();
				}
			)
		);
	}
}
