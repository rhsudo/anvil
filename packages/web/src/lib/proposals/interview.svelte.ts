// A goal setup's interview, written once for both layouts (DesktopInterview.svelte, PhoneInterview.svelte): one question
// open at a time, nothing preselected, and Send with whatever is answered. Talk it through sends what is filled in as
// drafts and moves the talk to the terminal.
import { goal } from '../api.ts';
import { Decision, type Proposal } from '../../client/anvil/v1/issue_pb.ts';
import { Form } from './drafts.svelte.ts';

type Option = { id: string; label: string; description?: string };
export type Question = { id: string; prompt: string; description?: string; reason?: string; options?: Option[]; recommended?: string[]; multiple?: boolean };
type Answer = { selected: string[]; custom: string; note: string; skipped: boolean };
/** `active`: the open question, or '' once the form is done. */
type Draft = { answers: Record<string, Answer>; active: string; overall: string };

const questionsOf = (p: Proposal) => (JSON.parse(p.json || '{}') as { questions?: Question[] }).questions ?? [];

export class Interview extends Form<Draft> {
	readonly questions: Question[];
	readonly #proposal: Proposal;
	readonly done = $derived.by(() => this.questions.filter((q) => this.answered(q)).length);

	constructor(proposal: Proposal) {
		const questions = questionsOf(proposal);
		super(proposal, {
			answers: Object.fromEntries(questions.map((q) => [q.id, { selected: [], custom: '', note: '', skipped: false }])),
			active: questions[0]?.id ?? '',
			overall: ''
		});
		this.questions = questions;
		this.#proposal = proposal;
	}

	answer = (q: Question) => this.draft.answers[q.id];
	labels(q: Question) {
		const a = this.answer(q);
		return [...(q.options ?? []).filter((o) => a.selected.includes(o.id)).map((o) => o.label), ...(a.custom.trim() ? [a.custom.trim()] : [])];
	}
	answered = (q: Question) => this.labels(q).length > 0;
	skipped = (q: Question) => this.answer(q).skipped && !this.answered(q);
	/** The answer in a line, or that it was skipped, with its note. */
	inShort(q: Question) {
		const note = this.answer(q).note.trim();
		return this.skipped(q) ? `Skipped${note ? ` · ${note}` : ''}` : this.labels(q).join(' · ');
	}
	recommendation = (q: Question) => (q.recommended ?? []).map((id) => q.options?.find((o) => o.id === id)?.label ?? id).join(', ');

	/** The next question after `q`, or none: the form is done. */
	next(q: Question) {
		this.draft.active = this.questions[this.questions.indexOf(q) + 1]?.id ?? '';
	}

	toggle(q: Question, option: string) {
		const a = this.answer(q);
		a.skipped = false;
		if (q.multiple) a.selected = a.selected.includes(option) ? a.selected.filter((o) => o !== option) : [...a.selected, option];
		else {
			a.selected = a.selected.includes(option) ? [] : [option];
			a.custom = '';
		}
	}

	/** Fills in the agent's recommendation. */
	use(q: Question) {
		const a = this.answer(q);
		a.skipped = false;
		a.selected = q.multiple ? [...(q.recommended ?? [])] : (q.recommended ?? []).slice(0, 1);
		if (!q.multiple) a.custom = '';
	}

	/** An answer of the reader's own. */
	other(q: Question, value: string) {
		const a = this.answer(q);
		a.custom = value;
		a.skipped = false;
		if (!q.multiple && value.trim()) a.selected = [];
	}

	skip(q: Question) {
		const a = this.answer(q);
		a.selected = [];
		a.custom = '';
		a.skipped = true;
		this.next(q);
	}

	submit(decision: Decision.APPROVE | Decision.TALK) {
		// An empty answer reaches the agent as "(skipped)", its note with it; a draft only when something is filled in.
		const sent = decision === Decision.TALK ? this.questions.filter((q) => this.answered(q) || this.answer(q).note.trim()) : this.questions;
		const answers = sent.map((q) => {
			const { selected, note } = this.answer(q);
			return { questionId: q.id, prompt: q.prompt, selected, answer: this.labels(q).join('; '), note };
		});
		const { sessionId, card } = this.#proposal;
		return this.decide(() => goal.decideGoalProposal({ sessionId, card, decision, feedback: this.draft.overall.trim(), json: JSON.stringify({ answers }) }));
	}
	send = () => this.submit(Decision.APPROVE);
	talk = () => this.submit(Decision.TALK);
}
