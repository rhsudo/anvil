// What the reader typed for each proposal, one per proposal, so that it outlives the panel that shows it: a
// change of layout, or a look at another page. A newer proposal starts clean, and a decided one's draft is dropped.
import { startRequest } from '../optimistic.ts';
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

	protected decide(call: () => Promise<unknown>) {
		this.error = '';
		startRequest(
			async () => {
				await call();
				delete drafts[this.#key];
			},
			(state, error) => {
				this.busy = state === 'pending';
				this.error = error;
			},
			() => (this.busy = false)
		);
	}
}
