// A pull request's page, written once for both layouts (Desktop.svelte, Phone.svelte): loading it, and what it waits for.
// Its tabs are tabs.svelte.ts's, its Summary summary.svelte.ts's, its people people.svelte.ts's, what can be done to it
// actions.svelte.ts's.
// Opening the page marks the PR read. A Forgejo PR's route and a Local PR's (`/local/pr`) both show it; a Local PR's
// Checks are its repository's own workflows, run by Anvil, and it has no tab in the strip.
import { untrack } from 'svelte';
import { pr } from '#lib/api.ts';
import { comments, loadThreads } from '#lib/comments.svelte.ts';
import { store, watchQueue } from '#lib/queue.svelte.ts';
import { review, setMarks, type PrRef } from '#lib/review.svelte.ts';
import type { GetPrResponse, ReviewThread } from '../../client/anvil/v1/pr_pb.ts';
import { Actions } from './actions.svelte.ts';
import { People } from './people.svelte.ts';
import { Summary } from './summary.svelte.ts';
import { Tabbed } from './tabs.svelte.ts';

/** One PR's page: create it as the page starts. It outlives a change of layout. */
export class PrView extends Tabbed {
	readonly local = $derived.by(() => !!this.prRef.local);
	/** The read has gone unanswered for 2 s: the page says what it waits for. */
	slow = $state(false);
	/** Retry: counts up, and the PR loads again. */
	#tries = $state(0);
	/** The reads `reload` sent, counted, and the newest one the page shows. */
	#asked = 0;
	#shown = 0;
	/** The PR's update time: a push or a comment changes it, and what depends on it is read again. */
	readonly updatedAt = $derived.by(() => this.p?.updatedAt ?? '');
	readonly state = $derived.by(() => (this.p?.merged ? 'merged' : this.p?.state === 'closed' ? 'closed' : this.p?.isDraft ? 'draft' : 'open'));

	/** Forgejo is slow or refused: what the queue already has of the PR, from Anvil's own memory. */
	readonly late = $derived.by(() => !this.local && !this.detail && (this.slow || !!this.error));
	readonly queued = $derived.by(() =>
		this.late ? store.snapshot?.rows.find((r) => r.member?.repo === `${this.prRef.owner}/${this.prRef.repo}` && r.member.number === this.prRef.index)?.member : undefined
	);
	readonly waiting = $derived.by(() => (this.late ? 'Waiting for Forgejo to answer…' : 'Loading pull request…'));

	/** The tab, in the URL (`?tab=changes`) so a reload or a link keeps it. */
	readonly tab = $derived.by(() => this.named ?? 'summary');
	readonly tabs = $derived.by(() => [{ id: 'summary' as const, label: 'Summary', href: this.tabHref('summary') }, ...this.shared]);

	readonly summary: Summary;
	readonly people: People;
	readonly actions: Actions;

	/** `at`: the PR, and the page's address up to its tab's query: `/pr/o/r/1?` or `/local/pr?path=…&n=1&`. */
	constructor(at: () => { prRef: PrRef; href: string }) {
		super(at);
		$effect(() => {
			if (!this.late) return;
			const abort = new AbortController();
			void watchQueue(abort.signal);
			return () => abort.abort();
		});
		// A Local PR's gates read the reader's own reviews: re-read it (and so its readiness) when its threads change, as a
		// posted review does. A Forgejo PR's approvals are other people's, and arrive with the queue. Either is read again
		// when its threads are on a newer commit than its files: a comment's line must be one of the lines that show.
		$effect(() => {
			const { data } = comments;
			if (data) untrack(() => (this.local || (this.p && this.p.headSha !== data.headSha)) && this.reload());
		});
		this.summary = new Summary(this);
		this.people = new People(this);
		this.actions = new Actions(this);
	}

	protected load() {
		const ref = this.prRef;
		void this.#tries;
		this.slow = false;
		const wait = setTimeout(() => (this.slow = true), 2_000);
		this.checksTally = '';
		this.commitCount = 0;
		const stop = this.read();
		untrack(() => {
			this.summary.reset();
			this.people.reset();
			this.actions.reset();
		});
		// The tab's count only: a PR whose checks cannot be read shows none, and the tab says why.
		let current = true;
		pr.getChecks({ pr: ref })
			.then((c) => current && (this.checksTally = c.tally))
			.catch(() => {});
		return () => {
			current = false;
			stop();
			clearTimeout(wait);
		};
	}

	readonly retry = () => void this.#tries++;

	/** After an action: the PR again (state, title, update time, marks), keeping what the page shows. The files stay as they
	 * are while their code does, so no diff is asked for or drawn again. */
	readonly reload = () => {
		const [ref, asked, turn] = [this.prRef, { ...review.answers }, ++this.#asked];
		const code = (r?: GetPrResponse) => [r?.pr?.headSha, ...(r?.files ?? []).map((f) => `${f.path} ${f.additions} ${f.deletions}`)].join('\n');
		pr.getPr({ pr: ref })
			.then((r) => {
				// A read from before the last one shown (a merge's, say) would put the old state back.
				if (ref !== this.prRef || turn < this.#shown) return;
				this.#shown = turn;
				setMarks(this.files, r.files, asked);
				this.detail = code(r) === code(this.detail) ? { ...r, files: this.files } : r;
			})
			.catch(() => {});
	};
	/** What was marked and done on another device meanwhile too. */
	protected override back() {
		super.back();
		this.reload();
	}

	/** The PR changed since it was read, so its review was refused: the PR and its threads again. What was typed stays. */
	readonly reread = async () => {
		if (!(await loadThreads(this.prRef))) return;
		this.reload();
		this.changes.finish.open = false;
		this.changes.finish.notice = 'Loaded again. Your comments and your review text are kept.';
	};

	/** A thread from Summary or the outdated list: Changes, at its line; one whose line left the diff, in that list. */
	readonly openThread = async (t: ReviewThread) => {
		await this.show('changes');
		if (t.outdated) comments.showOutdated = true;
		else await this.changes.jump(t.path, { side: t.side, line: t.line, end: t.line });
	};
}
