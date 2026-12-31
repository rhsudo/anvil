// Finishing a review, for both layouts (the donor's SubmitReviewDialog): the drafts waiting, and a review with them —
// Approve, Request changes or Comment. Forgejo takes only comments on your own PR.
import { comments, intoText, isLocal, keepOverall, overall, submitReview } from '#lib/comments.svelte.ts';

const VERDICTS = [
	{ id: 'comment', label: 'Comment', hint: 'Feedback without a verdict.' },
	{ id: 'approve', label: 'Approve', hint: 'Approve these changes.' },
	{ id: 'request-changes', label: 'Request changes', hint: 'Changes are needed before merging.' }
];

export class Finish {
	open = $state(false);
	event = $state('comment');
	#body = $state('');
	notice = $state('');
	/** How many reviews were posted from this page. */
	posted = $state(0);
	/** The review's text, kept on this device as it is typed. */
	get body() {
		return this.#body;
	}
	set body(text) {
		this.#body = text;
		keepOverall(text);
	}
	readonly drafts = $derived.by(() => comments.data?.drafts.length ?? 0);
	/** Of those, the ones the review puts in its text. */
	readonly intoText = $derived.by(() => comments.data?.drafts.filter(intoText).length ?? 0);
	/** The PR takes a review: it is open. A local review's comments go to the inbox, one by one. */
	readonly can = $derived.by(() => !!comments.data?.open && !isLocal());
	readonly verdicts = $derived.by(() =>
		VERDICTS.map((v) => {
			const blocked = !!comments.data?.isAuthor && v.id !== 'comment';
			const own = comments.ref?.local ? 'You can only comment on your own PR.' : 'Forgejo takes only comments on your own PR.';
			return { ...v, blocked, hint: blocked ? 'Not on your own PR' : v.hint, title: blocked ? own : v.hint };
		})
	);
	readonly ready = $derived.by(() => !comments.busy && (this.event === 'approve' || !!this.body.trim() || this.drafts > 0));
	readonly sends = $derived.by(() => (this.drafts ? `Sends ${this.drafts} ${this.drafts === 1 ? 'draft' : 'drafts'}.` : 'No drafts.'));

	/** Opens the form, or closes it. */
	readonly toggle = () => {
		this.open = !this.open;
		this.notice = comments.error = '';
	};

	/** Another PR: forget the last one's, and take back the text left on this one. */
	reset() {
		this.open = false;
		this.event = 'comment';
		this.#body = overall();
		this.notice = '';
	}

	/** Whether it was posted; a refusal is `comments.error`. */
	readonly submit = async () => {
		if (!this.ready) return false;
		const ref = comments.ref;
		const r = await submitReview(this.event, this.body);
		// Another PR may be open by now: its text stays.
		if (!r || comments.ref !== ref) return false;
		this.notice = r.folded ? `Review posted. ${r.folded} ${r.folded === 1 ? 'comment' : 'comments'} not on the diff went into its text.` : 'Review posted.';
		this.posted++;
		this.body = '';
		this.open = false;
		return true;
	};
}
