// The review of a proposal that is read (an issue, a goal's plan, a group's, or a step's corrected verify), written once
// for both layouts (DesktopReview.svelte, PhoneReview.svelte): comments on its parts, one on the whole, then the decision.
// The decision and the feedback are the agent's answer. A narrow port of Plannotator's annotate view (packages/ui:
// Viewer, CommentPopover, AnnotationPanel; MIT License, Copyright (c) Plannotator contributors): see docs/parity.md for
// what was left out.
import { exportAnnotations, type Annotation } from '../annotations.ts';
import { goal, issue } from '../api.ts';
import { GoalPrs } from '../../client/anvil/v1/goal_pb.ts';
import { Decision, type Proposal } from '../../client/anvil/v1/issue_pb.ts';
import { Form } from './drafts.svelte.ts';
import type { Quote } from './quote.ts';

type Groups = { groups: { n: number; title: string; facts: string[]; steps: { id: string; text: string; verify?: string | null }[] }[] };
/** The plan council's word on a goal plan (goals/council.rs), read before the plan reached the reader. */
type Council = { council?: { reported: boolean; challenges: { id: string; text: string; resolution: string }[] } };
/** `writing`: the comment being written, on its quote; `id`: one already made, being changed. `prs`: how many pull requests the goal opens. */
type Draft = { annotations: Annotation[]; overall: string; writing: (Quote & { comment: string; id?: string }) | null; prs: GoalPrs };

export class Review extends Form<Draft> {
	readonly proposal: Proposal;
	readonly #onapproved?: (issueId: string) => void;
	/** What it is, in words. */
	readonly noun: string;
	readonly groups: Groups['groups'];
	readonly council: Council['council'];
	/** Every comment, the overall one first. */
	readonly all = $derived.by<Annotation[]>(() => {
		const { overall, annotations } = this.draft;
		return overall.trim() ? [{ id: 'overall', type: 'GLOBAL_COMMENT', originalText: '', text: overall, offset: 0 }, ...annotations] : annotations;
	});
	/** What the pull request choice means; `warn`: one that is large to review. */
	readonly prsHelp = $derived.by(() => {
		if (this.draft.prs === GoalPrs.PER_GROUP) return { warn: false, text: 'Each builds on the one before. They merge oldest first, while later groups are built.' };
		if (this.groups.length > 2) return { warn: true, text: `All ${this.groups.length} groups land in one pull request: it is large to review, and nothing merges before the last group.` };
		return { warn: false, text: 'Nothing merges before the last group.' };
	});

	constructor(proposal: Proposal, onapproved?: (issueId: string) => void) {
		super(proposal, { annotations: [], overall: '', writing: null, prs: GoalPrs.PER_GROUP });
		this.proposal = proposal;
		this.#onapproved = onapproved;
		this.noun = proposal.kind === 'verify' ? 'verify correction' : proposal.kind;
		const parsed = proposal.kind === 'plan' ? (JSON.parse(proposal.json || '{}') as Partial<Groups> & Council) : {};
		this.groups = parsed.groups ?? [];
		this.council = parsed.council;
	}

	/** Starts a comment on `quote`, or opens the one already on a part of it. */
	write(quote: Quote) {
		const there = this.draft.annotations.find((a) => a.offset < quote.offset + quote.length && quote.offset < a.offset + (a.length ?? a.originalText.length));
		if (there) this.rewrite(there);
		else this.draft.writing = { ...quote, comment: '' };
	}
	rewrite({ id, originalText, offset, length = originalText.length, text }: Annotation) {
		this.draft.writing = { id, text: originalText, offset, length, comment: text };
	}

	/** Adds the comment being written, or changes the one it was. */
	comment() {
		const w = this.draft.writing;
		if (!w) return;
		const made: Annotation = { id: w.id ?? crypto.randomUUID(), type: 'COMMENT', originalText: w.text, text: w.comment, offset: w.offset, length: w.length };
		this.draft.annotations = w.id ? this.draft.annotations.map((a) => (a.id === w.id ? made : a)) : [...this.draft.annotations, made];
		this.draft.writing = null;
	}
	/** Ends the writing: with words, they are the comment; without, nothing changes. */
	keep = () => {
		if (this.draft.writing?.comment.trim()) this.comment();
		else this.draft.writing = null;
	};
	/** Deletes the comment being changed. */
	unwrite = () => {
		this.draft.annotations = this.draft.annotations.filter((a) => a.id !== this.draft.writing?.id);
		this.draft.writing = null;
	};

	remove({ id }: Annotation) {
		this.draft.annotations = this.draft.annotations.filter((a) => a.id !== id);
	}

	#submit(decision: Decision) {
		const { kind, issueId, sessionId, card } = this.proposal;
		const about: [string, string] = kind === 'issue' ? ['Issue Feedback', 'issue'] : kind === 'verify' ? ['Verify Feedback', 'verify correction'] : ['Plan Feedback', 'plan'];
		const feedback = decision === Decision.APPROVE || (decision === Decision.TALK && !this.all.length) ? '' : exportAnnotations(this.all, ...about);
		// The choice starts at two groups.
		const prs = this.groups.length > 1 && decision !== Decision.DENY && decision !== Decision.TALK ? this.draft.prs : GoalPrs.UNSPECIFIED;
		return this.decide(async () => {
			// Only an issue's proposal goes to the issues service.
			if (kind !== 'issue') return void (await goal.decideGoalProposal({ sessionId, card, decision, feedback, prs }));
			await issue.decideProposal({ sessionId, card, decision, feedback });
			if (decision !== Decision.DENY) this.#onapproved?.(issueId);
		});
	}
	approve = () => this.#submit(Decision.APPROVE);
	approveWithFeedback = () => this.#submit(Decision.APPROVE_WITH_FEEDBACK);
	deny = () => this.#submit(Decision.DENY);
	talk = () => this.#submit(Decision.TALK);
}
