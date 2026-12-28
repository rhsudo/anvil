// Finishing a review, for both layouts (the donor's SubmitReviewDialog): the drafts waiting, and a review with them —
// Approve, Request changes or Comment. Forgejo takes only comments on your own PR.
import { comments, intoText, submitReview } from '#lib/comments.svelte.ts';

const VERDICTS = [
	{ id: 'comment', label: 'Comment', hint: 'Feedback without a verdict.' },
	{ id: 'approve', label: 'Approve', hint: 'Approve these changes.' },
	{ id: 'request-changes', label: 'Request changes', hint: 'Changes are needed before merging.' }
];

export class Finish {
	open = $state(false);
	event = $state('comment');
	body = $state('');
	notice = $state('');
	readonly drafts = $derived.by(() => comments.data?.drafts.length ?? 0);
	/** Of those, the ones the review puts in its text. */
	readonly intoText = $derived.by(() => comments.data?.drafts.filter(intoText).length ?? 0);
	/** The PR takes a review: it is open. */
	readonly can = $derived.by(() => !!comments.data?.open);
	readonly verdicts = $derived.by(() =>
		VERDICTS.map((v) => {
			const blocked = !!comments.data?.isAuthor && v.id !== 'comment';
			return { ...v, blocked, hint: blocked ? 'Not on your own PR' : v.hint, title: blocked ? 'Forgejo takes only comments on your own PR.' : v.hint };
		})
	);
	readonly ready = $derived.by(() => !comments.busy && (this.event === 'approve' || !!this.body.trim() || this.drafts > 0));
	readonly sends = $derived.by(() => (this.drafts ? `Sends ${this.drafts} ${this.drafts === 1 ? 'draft' : 'drafts'}.` : 'No drafts.'));

	/** Opens the form, or closes it. */
	readonly toggle = () => {
		this.open = !this.open;
		this.notice = comments.error = '';
	};

	/** Another PR: forget the last one's. */
	reset() {
		this.open = false;
		this.event = 'comment';
		this.body = this.notice = '';
	}

	/** Whether it was posted; a refusal is `comments.error`. */
	readonly submit = async () => {
		if (!this.ready) return false;
		const r = await submitReview(this.event, this.body);
		if (!r) return false;
		this.notice = r.folded ? `Review posted. ${r.folded} ${r.folded === 1 ? 'comment' : 'comments'} not on the diff went into its text.` : 'Review posted.';
		this.body = '';
		this.open = false;
		return true;
	};
}
