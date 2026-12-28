// The Review tab (G14b), for both layouts: an AI code review, ported 1:1 from Plannotator's pi review. pi reviews the PR or
// the local review in a checkout (every tool but edit and write); its findings become the reader's drafts, under their
// lines in Changes. The setup, the run and its Cancel, the verdict, the findings by severity, and every draft copied as
// Plannotator's Markdown.
import { ConnectError } from '@connectrpc/connect';
import { untrack } from 'svelte';
import { aiReview } from '#lib/api.ts';
import { commentable, comments, loadThreads, same } from '#lib/comments.svelte.ts';
import { dateTime, mmss } from '#lib/duration.ts';
import { reviewMark, type ReviewMark } from '#lib/pr/marks.ts';
import type { PrRef } from '#lib/review.svelte.ts';
import { first, follow } from '#lib/stream.ts';
import type { AiReviewOptions, GetAiReviewSetupResponse, WatchAiReviewResponse } from '../../client/anvil/v1/ai_review_pb.ts';
import type { ReviewDraft } from '../../client/anvil/v1/pr_pb.ts';

export const PROMPTS = [
	{ value: 'standard', label: 'Standard: one careful pass' },
	{ value: 'deep', label: 'Deep: four passes, then validation' }
];
/** The severities, worst first, in words. */
export const SEVERITIES = [
	{ id: 'important', label: 'Important' },
	{ id: 'nit', label: 'Nit' },
	{ id: 'pre_existing', label: 'Pre-existing' }
];
const order = (d: ReviewDraft) => {
	const at = SEVERITIES.findIndex((s) => s.id === d.severity);
	return at < 0 ? SEVERITIES.length : at;
};

/** A finding's text in its problem and its "Fix: …", when the model wrote one. */
export const split = (body: string) => {
	const m = body.match(/^([\s\S]*?)\s*\bFix:\s*([\s\S]+)$/);
	return m ? { problem: m[1], fix: m[2] } : { problem: body, fix: '' };
};
/** Where in its file a finding is. */
export const lines = (d: ReviewDraft) => (d.line === 0 ? 'file' : d.startLine && d.startLine < d.line ? `L${d.startLine}–${d.line}` : `L${d.line}`);
/** Whether a finding has a line in the diff to open at. */
export const placed = (d: ReviewDraft) => !!d.path && d.line > 0 && commentable(d);

export interface AiReviewOf {
	prRef: PrRef;
	/** The tab is showing: its setup is read each time it opens. */
	open: boolean;
	/** Its state is followed: on the desktop for as long as the page is, on a phone while its tab shows. */
	follow: boolean;
}

/** Create it as the page starts: it outlives a change of tab and of layout. */
export class AiReview {
	readonly #of: () => AiReviewOf;
	readonly prRef = $derived.by(() => this.#of().prRef);
	readonly #open = $derived.by(() => this.#of().open);
	readonly #follow = $derived.by(() => this.#of().follow);

	/** The state as the server last sent it. */
	now = $state<WatchAiReviewResponse>();
	error = $state('');
	setup = $state<GetAiReviewSetupResponse>();
	setupError = $state('');
	options = $state<AiReviewOptions>();
	actionError = $state('');
	copied = $state('');
	#clock = $state(Date.now());
	/** How far a phone's review was scrolled when a finding opened. */
	place = 0;
	#last?: PrRef;
	/** Counts `retry`. */
	tries = $state(0);
	/** The review and result whose drafts were last read. */
	#loaded = '';

	readonly running = $derived.by(() => (this.now?.state.case === 'running' ? this.now.state.value : undefined));
	readonly result = $derived.by(() => this.now?.result);
	/** For the tab: a dot while a review runs, then its findings' count. */
	readonly mark: ReviewMark = $derived.by(() => reviewMark(this.now));
	readonly elapsed = $derived.by(() => mmss(this.#clock - Number(this.running?.startedMs ?? 0)));
	readonly written = $derived.by(() => (this.result ? dateTime(this.result.writtenMs) : ''));
	readonly models = $derived.by(() => (this.setup?.models ?? []).map((m) => ({ value: m.id, label: m.name })));
	readonly chosen = $derived.by(() => this.setup?.models.find((m) => m.id === this.options?.model));
	readonly levels = $derived.by(() => this.chosen?.thinking ?? []);

	/** The findings (drafts an AI review wrote, edited or not): important first, then by file and line. */
	readonly findings = $derived.by(() =>
		(comments.data?.drafts ?? []).filter((d) => d.severity && !d.replyTo).sort((a, b) => order(a) - order(b) || a.path.localeCompare(b.path) || a.line - b.line)
	);
	readonly unplaced = $derived.by(() => this.findings.filter((d) => !placed(d)));

	constructor(of: () => AiReviewOf) {
		this.#of = of;
		// First, so none of another review's verdict shows meanwhile. The same one read again (Refresh) keeps its own.
		$effect(() => {
			const ref = this.prRef;
			untrack(() => {
				this.copied = '';
				if (same(ref, this.#last)) return;
				this.#last = ref;
				this.now = undefined;
				this.error = this.actionError = '';
				this.place = 0;
			});
		});
		$effect(() => {
			const ref = this.prRef;
			void this.tries;
			if (!this.#follow) return;
			this.error = '';
			return follow(
				(signal) => aiReview.watchAiReview({ pr: ref }, { signal }),
				(s) => this.#take(ref, s),
				(e) => (this.error = e)
			);
		});
		// The setup (models, the last options), read when the tab opens on a review.
		$effect(() => {
			const ref = this.prRef;
			void this.tries;
			if (!this.#open) return;
			this.setup = undefined;
			this.setupError = '';
			aiReview.getAiReviewSetup({ pr: ref }).then(
				(s) => {
					if (ref !== this.prRef) return;
					this.setup = s;
					this.options = s.options;
					// No model saved yet, or one pi no longer lists: the first it lists.
					if (this.options && !s.models.some((m) => m.id === this.options!.model)) this.options.model = s.models[0]?.id ?? '';
				},
				(e) => ref === this.prRef && (this.setupError = ConnectError.from(e).rawMessage)
			);
		});
		$effect(() => {
			if (!this.running) return;
			const t = setInterval(() => (this.#clock = Date.now()), 1000);
			return () => clearInterval(t);
		});
	}

	#take(ref: PrRef, s: WatchAiReviewResponse) {
		this.now = s;
		// A result whose drafts were not read here yet (a run that ended while the tab was closed, too).
		const written = `${JSON.stringify(ref)}@${s.result?.writtenMs ?? ''}`;
		if (s.state.case === 'running' || !s.result || written === this.#loaded) return;
		this.#loaded = written;
		void loadThreads(ref);
	}

	/** Follows its state again, and reads the setup again, after either failed. */
	readonly retry = () => void this.tries++;
	/** The reader is back: a phone that slept lost its stream. */
	readonly back = () => void ((this.error || this.setupError) && this.retry());

	/** Its state read once, for the tab's mark while another tab shows. One that can't be read keeps what it showed. */
	peek() {
		const ref = this.prRef;
		if (this.#follow) return;
		first((signal) => aiReview.watchAiReview({ pr: ref }, { signal }))
			.then((s) => ref === this.prRef && !this.#follow && this.#take(ref, s))
			.catch(() => {});
	}

	async #act(what: () => Promise<unknown>) {
		this.actionError = this.copied = '';
		const ref = this.prRef;
		try {
			await what();
			return ref === this.prRef;
		} catch (e) {
			if (ref === this.prRef) this.actionError = ConnectError.from(e).rawMessage;
			return false;
		}
	}

	readonly run = async () => {
		const { options: o, levels } = this;
		if (!o) return;
		const options = { ...o, thinking: levels.includes(o.thinking) ? o.thinking : (levels[0] ?? '') };
		await this.#act(() => aiReview.startAiReview({ pr: this.prRef, options }));
	};
	readonly cancel = () => this.#act(() => aiReview.cancelAiReview({ pr: this.prRef }));

	readonly copy = async () => {
		const done = await this.#act(() => {
			// WebKit lets a page copy only within the tap: the text is promised there, and follows once the server has made it.
			const text = aiReview.getReviewMarkdown({ pr: this.prRef }).then((r) => new Blob([r.text], { type: 'text/plain' }));
			return Promise.all([text, navigator.clipboard.write([new ClipboardItem({ 'text/plain': text })])]);
		});
		if (done) this.copied = 'Copied as Markdown.';
	};
}
