// The Changes tab, for both layouts (the donor's PrChangesView): which files show, the one being read, what is Viewed, and
// the walk from one file not viewed to the next. A PR's page and a local review (G14) both have it, and differ only in the
// ref they read through. The desktop shows the diffs one under the other, each file folding once Viewed; a phone shows the
// list of files, or the one open file (`paged`).
import { ConnectError } from '@connectrpc/connect';
import { tick as rendered } from 'svelte';
import { goto } from '$app/navigation';
import { page } from '$app/state';
import { pr } from '#lib/api.ts';
import { phoneAppearance } from '#lib/diff.svelte.ts';
import { anchor, markJump } from '#lib/here.ts';
import { answersFor, failedTicks, fileViewed, folded, review, setNoise, setSymbols, tick, unfold, type Place, type PrRef } from '#lib/review.svelte.ts';
import { queued } from '#lib/structureQueue.ts';
import type { PrFile, SymbolRow } from '../../client/anvil/v1/pr_pb.ts';
import { Finish } from './finish.svelte.ts';
import { filesUnder, folderTree, Tree } from './tree.svelte.ts';

/** One file at a time (as GitLab offers): only the file being read shows, with Previous / Next under it. */
const ONE = 'anvil.changes.oneFile';

export interface ChangesOf {
	prRef: PrRef;
	files: PrFile[];
	/** The moves are matched: each file asks again for its notes. */
	moved: boolean;
	/** A phone: the list of files or one file, which the address names (`&file=`), so a reload and Back keep to it. */
	paged?: boolean;
	/** Where a phone's open file was opened from, when that isn't the list: Back leads there (`&from=`). */
	back?: string;
	/** One of the PR's commits, on a phone: the files are as it changed them, with marks of its own, and nothing of it goes
	 * in the PR's review state. */
	commit?: {
		sha: string;
		viewed: (path: string) => boolean;
		mark: (paths: string[], viewed: boolean) => void;
		/** Its marks that were not saved. */
		failed: { path: string; error: string }[];
		/** Goes to the next commit; none after the last. */
		next?: () => void;
	};
}

export { anchor };

export class Changes {
	readonly #of: () => ChangesOf;
	readonly prRef = $derived.by(() => this.#of().prRef);
	readonly files = $derived.by(() => this.#of().files);
	readonly moved = $derived.by(() => this.#of().moved);
	readonly commit = $derived.by(() => this.#of().commit);
	readonly back = $derived.by(() => this.#of().back);
	readonly #paged = $derived.by(() => !!this.#of().paged);
	readonly tree = new Tree();
	readonly finish = new Finish();

	filter = $state('');
	/** Only these files are listed: those that changed since they were read or are new, as they were when that was chosen. */
	only = $state.raw<string[]>();
	readonly #among = $derived.by(() => (this.only ? this.files.filter((f) => this.only?.includes(f.path)) : this.files));
	readonly shown = $derived.by(() => this.#among.filter((f) => f.path.toLowerCase().includes(this.filter.trim().toLowerCase())));
	/** The files in the order they are read: those that show; on a phone also those its search leaves out. */
	readonly order = $derived.by(() => (this.#paged ? filesUnder(folderTree(this.#among)) : this.shown));
	/** The file last gone to. */
	#cursor = $state<string>();
	/** A phone's open file; none: its list shows. */
	readonly open = $derived.by(() => (this.#paged ? this.#file(page.url.searchParams.get('file') ?? '') : undefined));
	/** Kept in the browser. The tree, a finding and the review keys go to a file the same way: they make it the one shown. */
	oneFile = $state(globalThis.localStorage?.getItem(ONE) === '1');
	readonly at = $derived.by(() => Math.max(0, this.order.findIndex((f) => f.path === (this.open?.path ?? this.#cursor))));
	readonly listed = $derived.by(() => (this.oneFile ? this.shown.slice(this.at, this.at + 1) : this.shown));
	/** The diffs' own scroll box: what "the top of the screen" means for the file being read. */
	scroller = $state<HTMLElement>();
	/** The files marked Viewed by the walk, for undo: the last one last. */
	#marked = $state<string[]>([]);
	readonly undoes = $derived.by(() => this.#marked.at(-1));
	/** How far a phone's list was scrolled when a file opened. */
	place = 0;
	/** The files whose symbols a phone's list asked for: on their way, read, or why not. */
	readonly #outlines = $state<Record<string, { read?: boolean; error?: string; symbols?: SymbolRow[] }>>({});

	/** How each file stands against what the reader last read of it, by path: the server's `SinceRead.status`. */
	#since = $state.raw<Record<string, string>>({});
	/** The files that had been read when `files` were first compared: only those ask what changed, so that one marked during
	 * this visit doesn't fold while it is read. */
	#came = $state.raw<{ files: PrFile[]; paths: string[] }>();
	readonly came = $derived.by(() => this.#came?.paths ?? []);
	readonly cameBack = (path: string) => this.came.includes(path);

	/** The line above the files, once some of them had been read when the page opened: what it says, and the files it counts. */
	readonly since = $derived.by(() => {
		if (this.commit || !this.#came?.paths.length) return undefined;
		const at = (status: string) => this.files.filter((f) => this.#since[f.path] === status).map((f) => f.path);
		const [changed, fresh, unknown] = [at('changed'), at('new'), at('not-known')];
		const files = (n: number, word = '') => `${n} ${word}${n === 1 ? 'file' : 'files'}`;
		const says = [
			changed.length && `${files(changed.length)} changed since you read ${changed.length === 1 ? 'it' : 'them'}`,
			fresh.length && files(fresh.length, 'new '),
			unknown.length && `${files(unknown.length)} can’t be compared with what you read`
		].filter(Boolean);
		return { text: says.join(', ') || 'No files changed since you read them', paths: [...changed, ...fresh, ...unknown] };
	});
	/** Lists only the files the line counts, or all of them again. */
	readonly toggleOnly = () => (this.only = this.only ? undefined : this.since?.paths);

	constructor(of: () => ChangesOf) {
		this.#of = of;
		$effect(() => this.#compare());
	}

	/** Asks what changed since the reader read the files, and again after each mark and review: the server decides. */
	#compare() {
		const { prRef, files } = this;
		if (this.commit || !files.length) return;
		void [Object.values(review.answers), this.finish.posted];
		let current = true;
		pr.getSinceRead({ pr: prRef })
			.then((r) => {
				if (!current) return;
				this.#since = Object.fromEntries(r.files.map((f) => [f.path, f.status]));
				if (this.#came?.files === files) return;
				this.only = undefined;
				this.#came = { files, paths: r.files.filter((f) => f.status !== 'never-read' && f.status !== 'new').map((f) => f.path) };
			})
			// Not known: every file shows whole, as one never read.
			.catch(() => {});
		return () => void (current = false);
	}

	setOneFile(on: boolean) {
		this.oneFile = on;
		localStorage.setItem(ONE, on ? '1' : '');
	}

	/** One file at a time: the one before or after. */
	async step(dir: 1 | -1) {
		const next = this.order[this.at + dir];
		if (!next) return;
		if (this.#paged) return this.#show(next.path, true);
		this.#cursor = next.path;
		await rendered();
		this.scroller?.scrollTo({ top: 0 });
	}

	readonly #file = (path: string) => this.files.find((f) => f.path === path);
	readonly viewed = (path: string) => (this.commit ? this.commit.viewed(path) : fileViewed(path, this.#file(path)?.viewed));
	readonly mark = (path: string | string[], viewed: boolean) => (this.commit ? this.commit.mark([path].flat(), viewed) : tick(this.prRef, [path].flat(), [], viewed));
	/** The marks that were not saved. */
	readonly failed = $derived.by(() => this.commit?.failed ?? failedTicks());
	/** A file's quiet changes; a commit hides none. */
	readonly noise = (path: string) => (this.commit ? undefined : review.files[path]?.noise);
	readonly symbols = (path: string) => (this.commit ? this.#outlines[path]?.symbols : review.files[path]?.symbols) ?? [];

	/** Goes to a file, or to one of its symbols (a folded file opens first), and marks the place. */
	readonly jump = async (path: string, row?: Place) => {
		if (this.only && !this.only.includes(path)) this.only = undefined;
		this.#cursor = path;
		if (row?.side === 'after') review.aims[path] = { start: row.line, end: Math.max(row.line, row.end) };
		if (this.#paged) {
			if (path !== this.open?.path) await this.#show(path);
			else if (!row) return;
		} else if (this.oneFile) await rendered();
		if (row && !this.#paged && folded(path, this.#file(path)?.viewed)) {
			unfold(path);
			await rendered();
		}
		// A hunk read before opens for the line.
		await rendered();
		const section = document.getElementById(anchor(path));
		if (!section) return;
		// shortcut: a removed symbol (old side) or one inside a hidden gap scrolls to its file; revealing it comes later.
		if (row && row.side === 'after' && markJump(section, row.line, Math.max(row.line, row.end))) return;
		section.scrollIntoView({ block: 'start' });
	};

	/** Forgets the place being read (another PR or review opened). */
	reset() {
		this.#cursor = undefined;
		this.#marked = [];
		this.#since = {};
		this.#came = undefined;
		this.only = undefined;
		for (const path of Object.keys(this.#outlines)) delete this.#outlines[path];
		this.place = 0;
		this.finish.reset();
	}

	/** Where the file being read is among those shown: the last one gone to, else the one at the top of the screen. */
	#reading(): number {
		const at = this.shown.findIndex((f) => f.path === this.#cursor);
		if (at >= 0) return at;
		const edge = (this.scroller?.getBoundingClientRect().top ?? 0) + 40;
		const top = this.shown.findIndex((f) => (document.getElementById(anchor(f.path))?.getBoundingClientRect().bottom ?? 0) > edge);
		return Math.max(top, 0);
	}

	/** The next unviewed file from `from`, in `dir`, wrapping; none when every file is viewed. */
	#unviewed(from: number, dir: 1 | -1 = 1): string | undefined {
		const all = this.order;
		for (let i = 1; i <= all.length; i++) {
			const { path } = all[(from + dir * i + all.length * i) % all.length];
			if (!this.viewed(path)) return path;
		}
	}
	readonly #go = (path: string | undefined) => void (path && (this.#paged ? this.#show(path, true) : this.jump(path)));

	/** The next file not viewed, or the one before. */
	readonly walk = (dir: 1 | -1) => this.#go(this.#unviewed(this.#reading(), dir));
	/** Marks the file being read Viewed and goes to the next unviewed one; on a viewed file, unticks it and stays. */
	readonly toggleRead = () => {
		const at = this.#reading();
		const path = this.shown[at]?.path;
		if (!path) return;
		if (this.viewed(path)) return this.mark(path, false);
		this.mark(path, true);
		this.#marked.push(path);
		this.#go(this.#unviewed(at));
	};
	/** Takes back the walk's last mark, and goes to its file. */
	readonly undo = () => {
		const path = this.#marked.pop();
		if (!path) return;
		this.mark(path, false);
		this.#go(path);
	};

	/** A phone's address of a file, or of the list. */
	readonly href = (path = '') => {
		// eslint-disable-next-line svelte/prefer-svelte-reactivity -- a one-off copy to build a link, never reactive
		const q = new URLSearchParams(page.url.search);
		if (path) q.set('file', path);
		else for (const k of ['file', 'from']) q.delete(k);
		return `${page.url.pathname}?${q}`;
	};
	/** `instead`: in the open file's place in the history, so Back leads to the list and not through every file read. */
	// eslint-disable-next-line svelte/no-navigation-without-resolve -- the page's own address; only the query differs
	readonly #show = (path: string, instead = false) => goto(this.href(path), { reset: false, replaceState: instead });

	readonly viewedCount = $derived.by(() => this.files.filter((f) => this.viewed(f.path)).length);
	/** The first file not viewed, in the list's order. */
	readonly first = $derived.by(() => this.#unviewed(-1));
	/** The next file not viewed after the open one. */
	readonly next = $derived.by(() => {
		const path = this.#unviewed(this.at);
		return path === this.open?.path ? undefined : path;
	});
	/** What a phone offers once every file is read: the review's form, or in a commit the next one. */
	readonly after = $derived.by(() => {
		if (this.commit) return this.commit.next && { label: 'next commit', go: this.commit.next };
		return this.finish.can ? { label: 'finish review…', go: this.finish.toggle } : undefined;
	});
	/** A phone's main button: marks the open file Viewed and opens the next one not viewed; after the last, what comes
	 * `after`, or the list. */
	readonly readNext = () => {
		const path = this.open?.path;
		if (!path) return;
		const next = this.next;
		if (!this.viewed(path)) {
			this.mark(path, true);
			this.#marked.push(path);
		}
		if (next) this.#go(next);
		else if (this.after) this.after.go();
		else void this.#show('');
	};
	/** Posts the review, then shows the list, which says so. */
	readonly submit = async () => {
		if ((await this.finish.submit()) && this.open) await this.#show('');
	};

	readonly outline = (path: string) => this.#outlines[path];
	/** Folds a file's symbols in the list, or unfolds them: those of a file not opened yet are read first. */
	readonly toggleSymbols = (path: string) => {
		this.tree.toggle(`file:${path}`);
		if (this.tree.isClosed(`file:${path}`) || (this.#outlines[path] && !this.#outlines[path].error) || this.symbols(path).length) return;
		const [ref, commit] = [this.prRef, this.commit?.sha ?? ''];
		const asked = answersFor(path);
		this.#outlines[path] = {};
		queued(
			() => pr.getFileParts({ pr: ref, path, structure: true, commit, quiet: { ...phoneAppearance.quiet }, moves: this.moved }),
			() => 0
		)
			.answer.then((r) => {
				if (ref !== this.prRef) return;
				this.#outlines[path] = { read: true, symbols: r.symbols };
				if (commit) return;
				setSymbols(path, r.symbols, r.outlineSummary, r.viewed, asked);
				setNoise(path, r.noise);
			})
			.catch((e) => {
				if (ref === this.prRef) this.#outlines[path] = { error: ConnectError.from(e).rawMessage };
			});
	};
}
