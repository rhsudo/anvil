// The Commits tab, for both layouts (the donor's PrCommitsView): the commits, newest first, and one of them at a time against
// its first parent, with Viewed marks of its own, apart from the PR's. Ranges, the parent picker, stacks, prefetch and Ask
// are not ported.
import { ConnectError } from '@connectrpc/connect';
import { goto } from '$app/navigation';
import { page } from '$app/state';
import { pr } from '#lib/api.ts';
import type { ChangesOf } from '#lib/changes/state.svelte.ts';
import { onReturn } from '#lib/onReturn.ts';
import { startRequest } from '#lib/optimistic.ts';
import type { PrRef } from '#lib/review.svelte.ts';
import type { Stats } from '../../client/anvil/v1/issue_pb.ts';
import type { GetCommitResponse, PrCommit } from '../../client/anvil/v1/pr_pb.ts';

export interface CommitsOf {
	prRef: PrRef;
	/** The PR's update time: a push lists the commits again; the open commit stays. */
	updatedAt: string;
	/** The commit in the URL (`?commit=`). */
	selected: string;
	/** A phone: the list or one commit, so none in the URL is the list and not the newest. */
	paged?: boolean;
}

/** Create it as the tab's component starts: it reads the commits, and the open one. */
export class Commits {
	readonly #of: () => CommitsOf;
	readonly prRef = $derived.by(() => this.#of().prRef);
	readonly #updatedAt = $derived.by(() => this.#of().updatedAt);
	readonly #selected = $derived.by(() => this.#of().selected);

	list = $state<PrCommit[]>();
	/** Local changes' branch stats (working, then idle since the last commit); unset for a PR. */
	stats = $state<Stats>();
	listError = $state('');

	/** The open commit: the address's, else the newest; on a phone none, and its list shows. */
	readonly sha = $derived.by(() => this.#selected || (this.#of().paged ? '' : (this.list?.[0]?.sha ?? '')));
	#answer = $state<{ sha: string; detail: GetCommitResponse }>();
	readonly detail = $derived.by(() => (this.#answer?.sha === this.sha ? this.#answer.detail : undefined));
	error = $state('');
	#attempt = $state(0);

	/** Ticks in flight or failed, by commit and path, over the commits' own marks (`detail.files[].viewed`). */
	#ticks = $state<Record<string, { sha: string; path: string; viewed: boolean; error: string }>>({});
	readonly #tick = (path: string) => this.#ticks[`${this.sha} ${path}`];
	readonly viewed = (path: string) => this.#tick(path)?.viewed ?? !!this.detail?.files.find((f) => f.path === path)?.viewed;
	/** Files that keep their fold though their mark changed on another device: one may be being read. */
	readonly #folds = $state<Record<string, boolean>>({});
	/** Whether a file is folded to its header: once Viewed, unless that was marked elsewhere. */
	readonly folded = (path: string) => this.#folds[`${this.sha} ${path}`] ?? this.viewed(path);
	readonly allViewed = $derived.by(() => !!this.detail?.files.length && this.detail.files.every((f) => this.viewed(f.path)));
	readonly unread = (c: PrCommit) => (c.sha === this.detail?.commit?.sha ? !this.allViewed : !c.viewed);
	/** The open commit's marks that were not saved. */
	readonly failed = $derived.by(() => Object.values(this.#ticks).filter((t) => t.error && t.sha === this.sha));

	constructor(of: () => CommitsOf) {
		this.#of = of;
		$effect(() => this.#read());
		$effect(() => this.#open());
		$effect(() => onReturn(this.#back));
	}

	#read() {
		const ref = this.prRef;
		void this.#updatedAt;
		let current = true;
		this.listError = '';
		pr.getCommits({ pr: ref })
			.then((r) => {
				if (!current) return;
				this.list = r.commits;
				this.stats = r.stats;
			})
			.catch((e) => current && (this.listError = ConnectError.from(e).rawMessage));
		return () => (current = false);
	}

	#open() {
		const [ref, sha] = [this.prRef, this.sha];
		void this.#attempt;
		if (!sha) return;
		let current = true;
		this.#answer = undefined;
		this.error = '';
		pr.getCommit({ pr: ref, sha })
			.then((r) => current && (this.#answer = { sha, detail: r }))
			.catch((e) => current && (this.error = ConnectError.from(e).rawMessage));
		return () => (current = false);
	}

	/** The reader is back: the marks made on another device meanwhile. The desktop keeps this tab while another shows. */
	readonly #back = () => {
		if (page.url.searchParams.get('tab') !== 'commits') return;
		const [ref, sha] = [this.prRef, this.sha];
		pr.getCommits({ pr: ref })
			.then((r) => ref === this.prRef && (this.list = r.commits))
			.catch(() => {});
		if (!this.detail) return;
		pr.getCommit({ pr: ref, sha })
			.then((r) => {
				if (ref !== this.prRef) return;
				for (const f of this.#answer?.sha === sha ? this.#answer.detail.files : []) {
					const now = r.files.find((x) => x.path === f.path);
					if (!now || now.viewed === f.viewed) continue;
					this.#folds[`${sha} ${f.path}`] ??= f.viewed;
					f.viewed = now.viewed;
				}
			})
			.catch(() => {});
	};

	readonly at = $derived.by(() => this.list?.findIndex((c) => c.sha === this.sha) ?? -1);
	/** The commit under the open one in the list. */
	readonly next = $derived.by(() => (this.at < 0 ? undefined : this.list?.[this.at + 1]?.sha));
	/** A phone's address of a commit, or of the list. */
	readonly href = (sha = '') => {
		// eslint-disable-next-line svelte/prefer-svelte-reactivity -- a one-off copy to build a link, never reactive
		const q = new URLSearchParams(page.url.search);
		q.delete('file');
		if (sha) q.set('commit', sha);
		else q.delete('commit');
		return `${page.url.pathname}?${q}`;
	};
	/** In the open one's place in the history, so Back leads to the list and not through every commit read. */
	// eslint-disable-next-line svelte/no-navigation-without-resolve -- the page's own address; only the query differs
	readonly #goNext = () => void goto(this.href(this.next), { reset: false, replaceState: true });
	/** The open commit's files as a phone's Changes shows them (PhoneChanges.svelte). */
	readonly changes = (): ChangesOf => ({
		prRef: this.prRef,
		files: this.detail?.files ?? [],
		moved: false,
		paged: true,
		commit: { sha: this.sha, viewed: this.viewed, mark: this.mark, failed: this.failed, next: this.next ? this.#goNext : undefined }
	});

	readonly retry = () => void this.#attempt++;

	/** Marks files of the open commit. It may be left before the answer: its row in the list takes it all the same. */
	readonly mark = (paths: string[], viewed: boolean) => {
		const { sha, prRef, detail } = this;
		if (!detail) return;
		const mine = paths.map((path) => {
			const key = `${sha} ${path}`;
			const was = this.viewed(path);
			this.#ticks[key] = { sha, path, viewed, error: '' };
			delete this.#folds[key];
			// As the state holds it: a later tick of the same file is another one, and keeps its own word.
			return { key, was, tick: this.#ticks[key] };
		});
		const still = () => mine.filter(({ key, tick }) => this.#ticks[key] === tick);
		startRequest(
			async () => {
				const r = await pr.setViewed({ pr: prRef, paths, viewed, commit: sha });
				for (const s of r.files) {
					const f = detail.files.find((f) => f.path === s.path);
					if (f) f.viewed = s.viewed;
				}
				const c = this.list?.find((c) => c.sha === sha);
				if (c) c.viewed = detail.files.every((f) => f.viewed);
			},
			(state, error) => {
				if (state === 'failed') for (const { was, tick } of still()) [tick.viewed, tick.error] = [was, error];
			},
			() => {
				for (const { key, tick } of still()) if (!tick.error) delete this.#ticks[key];
			}
		);
	};
}
