// A goal setup's facts, written once for both layouts (DesktopFacts.svelte, PhoneFacts.svelte). Every fact accepted or
// removed with no remark accepts them; with one, they are accepted with it or sent back to revise, as the reader
// chooses; one not decided sends them back. When the goal continues another, each fact is marked new, changed or kept,
// and kept ones arrive accepted. Talk it through sends the facts as they stand, as drafts, and moves the talk to the
// terminal.
import { goal } from '../api.ts';
import { Decision, type Proposal } from '../../client/anvil/v1/issue_pb.ts';
import { Form } from './drafts.svelte.ts';

type Fact = { id: string; text: string; automated?: boolean; test?: string };
/** `editing`: its words are being changed, in `draft`, a copy. */
export type Item = { id: string; text: string; test: string; automated: boolean; accepted: boolean; removed: boolean; comment: string; mark: '' | 'new' | 'changed' | 'kept'; editing: boolean; draft: string; commenting: boolean };
type Draft = { items: Item[]; overall: string };

function itemsOf(p: Proposal): Item[] {
	const { facts = [], previous = [] } = JSON.parse(p.json || '{}') as { facts?: Fact[]; previous?: Fact[] };
	return facts.map((f) => {
		const old = previous.find((x) => x.id === f.id);
		const mark = !previous.length ? '' : !old ? 'new' : old.text.trim() === f.text.trim() ? 'kept' : 'changed';
		return { id: f.id, text: f.text, test: f.test ?? '', automated: !!f.automated, accepted: mark === 'kept', removed: false, comment: '', mark, editing: false, draft: '', commenting: false };
	});
}

export class Facts extends Form<Draft> {
	readonly #proposal: Proposal;
	readonly live = $derived.by(() => this.draft.items.filter((i) => !i.removed));
	readonly removed = $derived.by(() => this.draft.items.filter((i) => i.removed));
	readonly accepted = $derived.by(() => this.live.filter((i) => i.accepted).length);
	readonly #open = $derived.by(() => this.live.length - this.accepted);
	readonly #commented = $derived.by(() => this.draft.items.filter((i) => i.comment.trim()).length);
	/** A fact is not decided: they can only be sent back to revise. */
	readonly revise = $derived.by(() => this.#open > 0);
	/** All decided, with something said: a fact's comment or the overall note. Accepted with it, or sent back. */
	readonly remarked = $derived.by(() => !this.revise && (this.#commented > 0 || !!this.draft.overall.trim()));
	/** What sending will do. */
	readonly outcome = $derived.by(() => {
		if (this.revise) return `${this.#open} not decided, ${this.#commented} commented: sending asks the agent to revise.`;
		return this.remarked ? 'All decided: accept them and the agent follows your feedback in the plan, or send them back to revise.' : 'All decided: sending accepts them.';
	});

	constructor(proposal: Proposal) {
		super(proposal, { items: itemsOf(proposal), overall: '' });
		this.#proposal = proposal;
	}

	acceptAll = () => this.live.forEach((f) => (f.accepted = true));

	edit(f: Item) {
		f.draft = f.text;
		f.editing = true;
	}
	/** The edit's words, unless it was left empty. */
	keep(f: Item) {
		if (f.draft.trim()) f.text = f.draft;
		f.editing = false;
	}

	remove(f: Item) {
		f.removed = true;
		f.accepted = false;
		f.editing = false;
	}

	#submit(decision: Decision) {
		// Talked through, each fact's comment goes with its draft.
		const said = decision === Decision.TALK ? [] : this.draft.items.filter((i) => i.comment.trim() || (!i.accepted && !i.removed));
		const about = said.length
			? `# Facts Feedback\n\n${said.map((i) => `- Fact ${i.id}${i.removed ? ', removed' : ''} (“${i.text}”): ${i.comment.trim() || 'not accepted yet'}`).join('\n')}`
			: '';
		const feedback = [about, this.draft.overall.trim()].filter(Boolean).join('\n\n');
		const facts = this.draft.items.map(({ id, text, test, automated, accepted, removed, comment }) => ({ id, text, test, automated, accepted, removed, comment }));
		const { sessionId, card } = this.#proposal;
		return this.decide(() => goal.decideGoalProposal({ sessionId, card, decision, feedback, json: JSON.stringify({ facts }) }));
	}
	accept = () => this.#submit(this.remarked ? Decision.APPROVE_WITH_FEEDBACK : Decision.APPROVE);
	sendBack = () => this.#submit(Decision.DENY);
	talk = () => this.#submit(Decision.TALK);
}
