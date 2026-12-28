// What a pull request's page (state.svelte.ts) and a local review's (../local-review/state.svelte.ts) share, for both
// layouts: reading it, the tabs with what their names show, and what is open in them, which the address names. A phone's
// tabs are drawn from it, so they are the same on both pages.
import { untrack } from 'svelte';
import { ConnectError } from '@connectrpc/connect';
import { goto } from '$app/navigation';
import { page } from '$app/state';
import { AiReview } from '#lib/ai-review/state.svelte.ts';
import { pr } from '#lib/api.ts';
import { Changes } from '#lib/changes/state.svelte.ts';
import { loadThreads, rereadThreads } from '#lib/comments.svelte.ts';
import { Guide } from '#lib/guide/state.svelte.ts';
import { assistant } from '#lib/mode.svelte.ts';
import { onReturn } from '#lib/onReturn.ts';
import { phoneWindow } from '#lib/phone.svelte.ts';
import { resetReview, type PrRef } from '#lib/review.svelte.ts';
import type { GetPrResponse } from '../../client/anvil/v1/pr_pb.ts';

/** Create it as the page starts. It outlives a change of layout. */
export abstract class Tabbed {
	readonly #at: () => { prRef: PrRef; href: string };
	/** The same object while the PR is the same: a new one loads it again. */
	readonly prRef = $derived.by(() => this.#at().prRef);
	detail = $state<GetPrResponse>();
	error = $state('');
	/** The PR's moves are matched (`GetMoves` answered): each file asks again for its notes. */
	moved = $state(false);

	// What the tabs show beside their names. On the desktop each mounted tab keeps its own; a phone reads them (`#marks`).
	commitCount = $state(0);
	/** The Checks tab's count ("5/6"), live while its tab is open. */
	checksTally = $state('');

	readonly p = $derived.by(() => this.detail?.pr);
	readonly loaded = $derived.by(() => !!this.p);
	readonly files = $derived.by(() => this.detail?.files ?? []);
	/** Changes with the code: what depends on it is read again. */
	abstract readonly updatedAt: string;

	/** The tab that shows. */
	abstract readonly tab: string;
	/** The tab the address names, when it is one of these. */
	protected readonly named = $derived.by(() => {
		const t = page.url.searchParams.get('tab');
		return t === 'changes' || t === 'commits' || t === 'checks' || (assistant() && (t === 'guide' || t === 'review')) ? t : undefined;
	});
	/** The open commit (`?commit=`), so a reload or a link keeps it; empty: the newest. */
	readonly commit = $derived.by(() => page.url.searchParams.get('commit') ?? '');
	/** The open check (`?job=`), as `job:<id>` or `status:<id>`; empty: the first listed. */
	readonly job = $derived.by(() => page.url.searchParams.get('job') ?? '');
	/** On a phone, the step of the open check whose log has the screen (`?step=`); `log` for a log that isn't split. */
	readonly step = $derived.by(() => (this.job && page.url.searchParams.get('step')) || '');
	/** On a phone, the open section of the guide (`?section=`), from 1; 0: their list shows. */
	readonly section = $derived.by(() => (this.tab === 'guide' && Number(page.url.searchParams.get('section'))) || 0);
	/** On a phone, one file, commit, check or section is open: it has the screen, and a top bar of its own. */
	readonly reading = $derived.by(() => ({ changes: !!this.changes.open, commits: !!this.commit, checks: !!this.job, guide: !!this.section })[this.tab] ?? false);
	/** On a phone, what opened the open file (`?from=`): a section of the guide, or the AI review. */
	readonly #from = $derived.by(() => {
		const from = page.url.searchParams.get('from') ?? '';
		if (!assistant()) return undefined;
		if (from === 'review') return this.tabHref('review');
		const n = /^guide-(\d+)$/.exec(from)?.[1];
		return n && this.sectionHref(Number(n) - 1);
	});
	protected readonly shared = $derived.by(() => [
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

	/** `at`: the PR, and the page's address up to its tab's query: `/pr/o/r/1?` or `/local/pr?path=…&n=1&`. */
	constructor(at: () => { prRef: PrRef; href: string }) {
		this.#at = at;
		$effect(() => this.load());
		$effect(() => onReturn(() => this.loaded && this.back()));
		// The marks of the tabs a phone doesn't mount, read again when a tab is left.
		$effect(() => {
			void [this.prRef, this.tab, assistant()];
			if (this.loaded && phoneWindow()) untrack(() => this.#marks());
		});
		this.changes = new Changes(() => ({ prRef: this.prRef, files: this.files, moved: this.moved, paged: phoneWindow(), back: this.#from }));
		// On the desktop both tabs are followed while the page is open; on a phone, the one that shows.
		const follows = (tab: string) => this.loaded && assistant() && (!phoneWindow() || this.tab === tab);
		this.guide = new Guide(() => ({ prRef: this.prRef, files: this.files, follow: follows('guide') }));
		this.aiReview = new AiReview(() => ({ prRef: this.prRef, open: this.loaded && this.tab === 'review', follow: follows('review') }));
	}

	/** Reads what `prRef` names, and all the page shows of it; its answer stops it. */
	protected abstract load(): () => void;

	/** The PR with its files and moves, and its threads; nothing of the last one stays. */
	protected read(done?: () => void) {
		const ref = this.prRef;
		let current = true;
		this.detail = undefined;
		this.error = '';
		this.moved = false;
		resetReview();
		// Untracked: it reads and writes the comments store, which would run this effect again.
		untrack(() => {
			void loadThreads(ref);
			this.changes.reset();
		});
		pr.getPr({ pr: ref })
			.then((r) => {
				if (!current) return;
				this.detail = r;
				done?.();
				// Matching reads the PR's files on the server; the diffs show meanwhile, and the notes come after.
				pr.getMoves({ pr: ref })
					.then((m) => current && (this.moved = m.paths.length > 0))
					.catch(() => {});
			})
			.catch((e) => current && (this.error = ConnectError.from(e).rawMessage));
		return () => void (current = false);
	}

	/** The reader is back: what was written on another device meanwhile, and what a phone that slept lost. */
	protected back() {
		void rereadThreads();
		this.guide.back();
		this.aiReview.back();
		if (phoneWindow()) this.#marks();
	}

	/** What the tabs show beside their names, read once, for a layout that mounts one tab at a time. A tab whose state
	 * can't be read keeps what it showed, and says why when it opens. */
	#marks() {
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
}
