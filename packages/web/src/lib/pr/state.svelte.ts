// A pull request's page, written once for both layouts (Desktop.svelte, Phone.svelte): loading it, what it waits for, its
// tab in the URL, and what each tab's name shows. Its Summary is summary.svelte.ts's, its people people.svelte.ts's,
// what can be done to it actions.svelte.ts's.
// Opening the page marks the PR read. A Forgejo PR's route and a Local PR's (`/local/pr`) both show it; a Local PR's
// Checks are its repository's own workflows, run by Anvil, and it has no tab in the strip.
import { untrack } from 'svelte';
import { ConnectError } from '@connectrpc/connect';
import { goto } from '$app/navigation';
import { page } from '$app/state';
import { AiReview } from '#lib/ai-review/state.svelte.ts';
import { pr } from '#lib/api.ts';
import { Changes } from '#lib/changes/state.svelte.ts';
import { comments, loadThreads, rereadThreads } from '#lib/comments.svelte.ts';
import { Guide } from '#lib/guide/state.svelte.ts';
import { assistant } from '#lib/mode.svelte.ts';
import { onReturn } from '#lib/onReturn.ts';
import { phoneWindow } from '#lib/phone.svelte.ts';
import { store, watchQueue } from '#lib/queue.svelte.ts';
import { resetReview, review, setMarks, type PrRef } from '#lib/review.svelte.ts';
import type { GetPrResponse, ReviewThread } from '../../client/anvil/v1/pr_pb.ts';
import { Actions } from './actions.svelte.ts';
import { People } from './people.svelte.ts';
import { Summary } from './summary.svelte.ts';

/** One PR's page: create it as the page starts. It outlives a change of layout. */
export class PrView {
	readonly #at: () => { prRef: PrRef; href: string };
	/** The same object while the PR is the same: a new one loads it again. */
	readonly prRef = $derived.by(() => this.#at().prRef);
	readonly local = $derived.by(() => !!this.prRef.local);
	detail = $state<GetPrResponse>();
	error = $state('');
	/** The read has gone unanswered for 2 s: the page says what it waits for. */
	slow = $state(false);
	/** Retry: counts up, and the PR loads again. */
	#tries = $state(0);
	/** The PR's moves are matched (`GetMoves` answered): each file asks again for its notes. */
	moved = $state(false);

	// What the tabs show beside their names. On the desktop each mounted tab keeps its own; a phone reads them (`readMarks`).
	commitCount = $state(0);
	/** The Checks tab's count ("5/6"): read with the PR, then live while the desktop's tab is open. */
	checksTally = $state('');

	readonly p = $derived.by(() => this.detail?.pr);
	readonly loaded = $derived.by(() => !!this.p);
	/** The PR's update time: a push or a comment changes it, and what depends on it is read again. */
	readonly updatedAt = $derived.by(() => this.p?.updatedAt ?? '');
	readonly files = $derived.by(() => this.detail?.files ?? []);
	readonly state = $derived.by(() => (this.p?.merged ? 'merged' : this.p?.state === 'closed' ? 'closed' : this.p?.isDraft ? 'draft' : 'open'));

	/** Forgejo is slow or refused: what the queue already has of the PR, from Anvil's own memory. */
	readonly late = $derived.by(() => !this.local && !this.detail && (this.slow || !!this.error));
	readonly queued = $derived.by(() =>
		this.late ? store.snapshot?.rows.find((r) => r.member?.repo === `${this.prRef.owner}/${this.prRef.repo}` && r.member.number === this.prRef.index)?.member : undefined
	);
	readonly waiting = $derived.by(() => (this.late ? 'Waiting for Forgejo to answer…' : 'Loading pull request…'));

	/** The tab, in the URL (`?tab=changes`) so a reload or a link keeps it. */
	readonly tab = $derived.by(() => {
		const t = page.url.searchParams.get('tab');
		return t === 'changes' || t === 'commits' || t === 'checks' || (assistant() && (t === 'guide' || t === 'review')) ? t : 'summary';
	});
	/** The open commit (`?commit=`), so a reload or a link keeps it; empty: the newest. */
	readonly commit = $derived.by(() => page.url.searchParams.get('commit') ?? '');
	/** The open check (`?job=`), as `job:<id>` or `status:<id>`; empty: the first listed. */
	readonly job = $derived.by(() => page.url.searchParams.get('job') ?? '');
	/** On a phone, the step of the open check whose log has the screen (`?step=`); `log` for a log that isn't split. */
	readonly step = $derived.by(() => (this.job && page.url.searchParams.get('step')) || '');
	/** On a phone, the open section of the guide (`?section=`), from 1; 0: their list shows. */
	readonly section = $derived.by(() => (this.tab === 'guide' && Number(page.url.searchParams.get('section'))) || 0);
	/** On a phone, what opened the open file (`?from=`): a section of the guide, or the AI review. */
	readonly #from = $derived.by(() => {
		const from = page.url.searchParams.get('from') ?? '';
		if (!assistant()) return undefined;
		if (from === 'review') return this.tabHref('review');
		const n = /^guide-(\d+)$/.exec(from)?.[1];
		return n && this.sectionHref(Number(n) - 1);
	});
	readonly tabs = $derived.by(() => [
		{ id: 'summary' as const, label: 'Summary', href: this.tabHref('summary') },
		{ id: 'changes' as const, label: 'Changes', count: this.files.length, href: this.tabHref('changes') },
		{ id: 'commits' as const, label: 'Commits', count: this.commitCount || '', href: this.tabHref('commits', this.commit) },
		{ id: 'checks' as const, label: 'Checks', count: this.checksTally, href: this.tabHref('checks', this.job) },
		// Quiet mode: no AI tab; what they wrote stays on the server and shows again in Assistant mode.
		...(assistant()
			? [
					{ id: 'guide' as const, label: 'Guide', href: this.tabHref('guide'), ...this.guide.mark },
					{ id: 'review' as const, label: 'Review', href: this.tabHref('review'), ...this.aiReview.mark }
				]
			: [])
	]);

	readonly changes: Changes;
	readonly guide: Guide;
	readonly aiReview: AiReview;
	readonly summary: Summary;
	readonly people: People;
	readonly actions: Actions;

	/** `at`: the PR, and the page's address up to its tab's query: `/pr/o/r/1?` or `/local/pr?path=…&n=1&`. */
	constructor(at: () => { prRef: PrRef; href: string }) {
		this.#at = at;
		$effect(() => this.#load());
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
		$effect(() => onReturn(this.#back));
		this.changes = new Changes(() => ({ prRef: this.prRef, files: this.files, moved: this.moved, paged: phoneWindow(), back: this.#from }));
		// On the desktop both tabs are followed while the page is open; on a phone, the one that shows.
		const follows = (tab: string) => this.loaded && assistant() && (!phoneWindow() || this.tab === tab);
		this.guide = new Guide(() => ({ prRef: this.prRef, files: this.files, follow: follows('guide') }));
		this.aiReview = new AiReview(() => ({ prRef: this.prRef, open: this.loaded && this.tab === 'review', follow: follows('review') }));
		this.summary = new Summary(this);
		this.people = new People(this);
		this.actions = new Actions(this);
	}

	#load() {
		const ref = this.prRef;
		void this.#tries;
		let current = true;
		this.detail = undefined;
		this.error = '';
		this.slow = false;
		const wait = setTimeout(() => (this.slow = true), 2_000);
		this.moved = false;
		this.checksTally = '';
		this.commitCount = 0;
		resetReview();
		// Untracked: it reads and writes the comments store, which would run this effect again.
		untrack(() => {
			void loadThreads(ref);
			this.changes.reset();
			this.summary.reset();
			this.people.reset();
			this.actions.reset();
		});
		pr.getPr({ pr: ref })
			.then((r) => {
				if (!current) return;
				this.detail = r;
				// Matching reads the PR's files on the server; the diffs show meanwhile, and the notes come after.
				pr.getMoves({ pr: ref })
					.then((m) => current && (this.moved = m.paths.length > 0))
					.catch(() => {});
			})
			.catch((e) => current && (this.error = ConnectError.from(e).rawMessage));
		// The tab's count only: a PR whose checks cannot be read shows none, and the tab says why.
		pr.getChecks({ pr: ref })
			.then((c) => current && (this.checksTally = c.tally))
			.catch(() => {});
		return () => {
			current = false;
			clearTimeout(wait);
		};
	}

	readonly retry = () => void this.#tries++;

	/** After an action: the PR again (state, title, update time, marks), keeping what the page shows. The files stay as they
	 * are while their code does, so no diff is asked for or drawn again. */
	readonly reload = () => {
		const [ref, asked] = [this.prRef, { ...review.answers }];
		const code = (r?: GetPrResponse) => [r?.pr?.headSha, ...(r?.files ?? []).map((f) => `${f.path} ${f.additions} ${f.deletions}`)].join('\n');
		pr.getPr({ pr: ref })
			.then((r) => {
				if (ref !== this.prRef) return;
				setMarks(this.files, r.files, asked);
				this.detail = code(r) === code(this.detail) ? { ...r, files: this.files } : r;
			})
			.catch(() => {});
	};
	/** The reader is back: what was written, marked and done on another device meanwhile. */
	readonly #back = () => {
		if (!this.loaded) return;
		void rereadThreads();
		this.reload();
		this.guide.back();
		this.aiReview.back();
	};

	/** The PR changed since it was read, so its review was refused: the PR and its threads again. What was typed stays. */
	readonly reread = async () => {
		if (!(await loadThreads(this.prRef))) return;
		this.reload();
		this.changes.finish.open = false;
		this.changes.finish.notice = 'Loaded again. Your comments and your review text are kept.';
	};

	/** What the tabs show beside their names, read once, for a layout that mounts one tab at a time. A tab whose state
	 * can't be read keeps what it showed, and says why when it opens. */
	readMarks() {
		const ref = this.prRef;
		const keep = <T>(answer: Promise<T>, set: (value: T) => void) => void answer.then((v) => ref === this.prRef && set(v)).catch(() => {});
		keep(pr.getCommits({ pr: ref }), (r) => (this.commitCount = r.commits.length));
		keep(pr.getChecks({ pr: ref }), (c) => (this.checksTally = c.tally));
		if (!assistant()) return;
		this.guide.peek();
		this.aiReview.peek();
	}

	/** The tab's link; `at` is its open commit (Commits) or check (Checks). */
	tabHref(t: string, at = '') {
		return `${this.#at().href}tab=${t}${at ? `&${t === 'checks' ? 'job' : 'commit'}=${encodeURIComponent(at)}` : ''}`;
	}
	// eslint-disable-next-line svelte/no-navigation-without-resolve -- the route resolves `href`; only the query differs
	readonly show = (t: string, at = '') => goto(this.tabHref(t, at), { reset: false });

	readonly sectionHref = (i: number) => `${this.tabHref('guide')}&section=${i + 1}`;
	/** A phone's address of a file in Changes, opened from elsewhere: Back leads there. */
	readonly fileHref = (path: string, from: string) => `${this.tabHref('changes')}&file=${encodeURIComponent(path)}&from=${from}`;
	/** Marks a section of the guide reviewed, and opens the next one not reviewed, in its place in the history; after the last,
	 * the list. */
	readonly readSection = async (i: number) => {
		const next = this.guide.unread(i);
		if (!this.guide.reviewed(i)) this.guide.toggle(i);
		// eslint-disable-next-line svelte/no-navigation-without-resolve -- the route resolves `href`; only the query differs
		await goto(next === undefined ? this.tabHref('guide') : this.sectionHref(next), { reset: false, replaceState: true });
	};

	/** A finding from the Review tab, or the code behind the guide's picture: Changes, at its lines. */
	readonly findingAt = async (path: string, start: number, end: number, from = 'review') => {
		// eslint-disable-next-line svelte/no-navigation-without-resolve -- the route resolves `href`; only the query differs
		await (phoneWindow() ? goto(this.fileHref(path, from), { reset: false }) : this.show('changes'));
		await this.changes.jump(path, { side: 'after', line: start, end });
	};
	/** A thread from Summary or the outdated list: Changes, at its line; one whose line left the diff, in that list. */
	readonly openThread = async (t: ReviewThread) => {
		await this.show('changes');
		if (t.outdated) comments.showOutdated = true;
		else await this.changes.jump(t.path, { side: t.side, line: t.line, end: t.line });
	};
}
