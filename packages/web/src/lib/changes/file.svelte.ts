// One file's diff, for both layouts: hunks with their range headers and breadcrumbs, and the gap bars between them. The
// server works out every part; the reader's clicks on gap bars, the definitions they show and the scopes they collapse are
// view state, sent back with each request. The first request is the patch alone (crumbs from hunk headers); the second
// asks for the file's structure, so crumbs resolve in place.
import { ConnectError } from '@connectrpc/connect';
import { tick as rendered, untrack } from 'svelte';
import { pr } from '#lib/api.ts';
import type { Quiet } from '#lib/appearance.ts';
import { sliceLines, type SliceNote } from '#lib/diff.svelte.ts';
import { markJump } from '#lib/here.ts';
import { answersFor, openHidden, review, setNoise, setSymbols, unticking, type Place, type PrRef } from '#lib/review.svelte.ts';
import { distanceOf, queued } from '#lib/structureQueue.ts';
import { readKey } from './hidden.ts';
import type { Crumb, DefinitionReveal, DiffHunk, DiffPart, FileNoise, GapReveal, PrFile, SinceRead, SymbolRow } from '../../client/anvil/v1/pr_pb.ts';

/** How many hidden lines one tap on a gap's arrow shows. */
export const STEP = 20;

export interface FileDiffOf {
	prRef: PrRef;
	file: PrFile;
	/** The PR's moves are matched: ask for this file's notes. */
	moves: boolean;
	/** One of the PR's commits: the file in that commit. Its outline stays here, apart from the PR's review state. */
	commit: string;
	/** The quiet changes this layout hides. */
	quiet: Quiet;
	/** The reader had read the file when the page opened: ask what changed since. */
	cameBack?: boolean;
	/** The lines with a comment, as `spotsIn` lists them: their hunks don't fold. Read as it draws, never to ask. */
	spots: () => string;
	onjump?: (path: string, place?: Place) => void;
}

/** What the diff draws, in order: a part, or a run of hunks read before, folded to one bar. */
export type Row = { key: string; part: DiffPart; read?: undefined } | { key: string; read: DiffHunk[] };

/** Create it as the file's component starts: it asks for the file, and again as the reader changes what shows. */
export class FileDiff {
	readonly #of: () => FileDiffOf;
	readonly file = $derived.by(() => this.#of().file);
	readonly #commit = $derived.by(() => this.#of().commit);
	#own = $state<{ symbols: SymbolRow[]; summary: string }>({ symbols: [], summary: '' });
	/** The outline: the file's review items, as the tree lists them. */
	readonly items = $derived.by(() => (this.#commit ? this.#own.symbols : (review.files[this.file.path]?.symbols ?? [])).filter((r) => r.item));
	readonly summary = $derived.by(() => (this.#commit ? this.#own.summary : review.files[this.file.path]?.summary));

	#clicks = $state<Pick<GapReveal, 'gap' | 'direction'>[]>([]);
	#shows = $state<{ reveal: DefinitionReveal; afterReveals: number }[]>([]);
	#collapsed = $state<string[]>([]);
	#structure = $state(false);
	/** The file's structure has arrived (crumbs resolved, outline read): tests wait on it rather than on time. */
	structured = $state(false);
	#ownOpened = $state<string[]>([]);
	/** What the reader opened of what this diff hides (`hidden.ts` names the keys): kept with the review, so that the list of
	 * hidden changes opens them too; a commit's here. */
	readonly #opened = $derived.by(() => (this.#commit ? this.#ownOpened : (review.opened[this.file.path] ?? [])));
	/** The quiet ones among them. A string: a hunk read before opens without asking for the file again. */
	readonly #shownNoise = $derived.by(() => this.#opened.filter((k) => k === 'file' || /^h\d/.test(k)).join(' '));
	/** An unchanged rename the reader asked to see. */
	readonly whole = $derived.by(() => this.#opened.includes('whole'));
	noise = $state<FileNoise>();
	readonly quietHidden = $derived.by(() => !!this.noise?.allHidden && !this.#opened.includes('file'));
	/** A lock file is quiet until the reader opens it: not even asked for, so a big one costs nothing. */
	readonly lockHidden = $derived.by(() => this.file.lockFile && !this.#opened.includes('lock'));
	parts = $state<DiffPart[]>([]);
	/** The parts that show: none while the whole file is quiet and hidden. */
	readonly shown = $derived.by(() => (this.quietHidden ? [] : this.parts));
	/** The file against what the reader last read of it, when it was asked for. */
	since = $state<SinceRead>();
	/** Derived, so that a mark on any other file, or on this one, doesn't ask for it again. */
	readonly #unticking = $derived.by(() => !!this.#of().cameBack && unticking(this.file.path));
	/** `shown`, each run of hunks read before as one row, with the gaps no hunk that shows is beside. */
	readonly rows = $derived.by(() => {
		const parts = this.shown;
		const folds = parts.map(({ part }) => part.case === 'hunk' && this.#folds(part.value));
		const rows: Row[] = [];
		for (const [i, p] of parts.entries()) {
			if (p.part.case === 'hunk' && folds[i]) {
				const run = rows.at(-1)?.read;
				if (run) run.push(p.part.value);
				else rows.push({ key: `r${p.part.value.key}`, read: [p.part.value] });
			} else if (p.part.case === 'hunk' || parts.length === 1 || folds[i - 1] === false || folds[i + 1] === false) rows.push({ key: partKey(p), part: p });
		}
		return rows;
	});
	status = $state('');
	error = $state('');
	loading = $state(true);
	/** The element the diff is drawn in. */
	host = $state<HTMLElement>();
	/** Its code can be shown, once it is here. */
	readonly code = $derived.by(() => (this.file.hasPatch || this.whole) && !this.error && !this.file.binary);
	/** A crumb's jump waiting for its definition to be shown. */
	#here: { start: number; end: number } | undefined;

	constructor(of: () => FileDiffOf) {
		this.#of = of;
		$effect(() => this.#ask());
	}

	/** A hunk read before folds, unless the reader opened it, jumped into it, or it holds a comment. */
	#folds(hunk: DiffHunk): boolean {
		if (!hunk.readBefore || this.whole || this.#opened.includes('file') || this.#opened.includes(readKey(hunk.key))) return false;
		const kept = this.#of().spots().split(' ');
		const aim = review.aims[this.file.path];
		const aimed = (l: string) => aim && l.startsWith('after:') && Number(l.slice(6)) >= aim.start && Number(l.slice(6)) <= aim.end;
		return !hunk.slices.some((s) => sliceLines(s.patch).some((l) => kept.includes(l) || aimed(l)));
	}

	#ask() {
		if (this.lockHidden) {
			this.loading = false;
			return;
		}
		const { prRef, file, moves, commit, quiet, cameBack } = this.#of();
		if (this.#unticking) {
			this.loading = true;
			return;
		}
		const request = {
			pr: prRef,
			path: file.path,
			reveals: this.#clicks.map((c) => ({ ...c })),
			shows: this.#shows.map((s) => ({ ...s })),
			collapsed: [...this.#collapsed],
			structure: this.#structure,
			quiet: { ...quiet },
			shownNoise: this.#shownNoise.split(' ').filter(Boolean),
			moves,
			whole: this.whole,
			sinceRead: cameBack,
			commit
		};
		let current = true;
		this.loading = true;
		// Read without tracking: a tick's answer must not ask for the file again.
		const asked = untrack(() => answersFor(file.path));
		const send = () => pr.getFileParts(request);
		// Untracked too: where this file is on screen must not ask for it again.
		const turn = request.structure ? untrack(() => queued(send, () => distanceOf(this.host))) : undefined;
		(turn?.answer ?? send())
			.then(async (r) => {
				if (!current) return;
				// What showed as new stays open once it is marked read.
				if (r.since) this.showRead(r.parts.flatMap(({ part }) => (part.case === 'hunk' && !part.value.readBefore ? [part.value] : [])));
				this.parts = r.parts;
				this.since = r.since;
				this.status = r.gapStatus;
				this.error = '';
				if (request.structure && commit) this.#own = { symbols: r.symbols, summary: r.outlineSummary };
				else if (request.structure) {
					setSymbols(file.path, r.symbols, r.outlineSummary, r.viewed, asked);
					this.noise = r.noise;
					setNoise(file.path, r.noise);
				}
				if (request.structure) this.structured = true;
				this.#structure = true;
				if (this.#here && this.host) {
					const { start, end } = this.#here;
					this.#here = undefined;
					// Once the new slices are attached: unchanged ones have their rows, new ones mark as they draw.
					await rendered();
					markJump(this.host, start, end);
				}
			})
			.catch((e) => {
				if (current) this.error = ConnectError.from(e).rawMessage;
			})
			.finally(() => {
				if (current) this.loading = false;
			});
		return () => {
			current = false;
			turn?.drop();
		};
	}

	/** Shows a gap's hidden lines: a few `down` or `up`, or `all`. */
	readonly reveal = (gap: number, direction: string) => () => (this.#clicks = [...this.#clicks, { gap, direction }]);
	readonly show = (r: DefinitionReveal) => (this.#shows = [...this.#shows, { reveal: { ...r }, afterReveals: this.#clicks.length }]);
	readonly collapse = (scope: string) => (this.#collapsed = [...this.#collapsed, scope]);
	/** Opens what is hidden by its keys, for the rest of the visit. */
	readonly open = (...keys: string[]) => {
		if (this.#commit) this.#ownOpened = [...this.#ownOpened, ...keys];
		else openHidden(this.file.path, keys);
	};
	/** Opens a run of hunks read before, for the rest of the visit. */
	readonly showRead = (run: DiffHunk[]) => this.open(...run.map((h) => readKey(h.key)));
	/** A crumb's jump: show its definition if part of it is hidden, then mark it where it is. */
	readonly jump = async (crumb: Crumb) => {
		review.aims[this.file.path] = { start: crumb.start, end: crumb.start };
		if (crumb.reveal) {
			this.#here = { start: crumb.start, end: crumb.end };
			this.show(crumb.reveal);
			return;
		}
		await rendered();
		if (this.host) markJump(this.host, crumb.start, crumb.end);
	};
	/** A move note's link: the other end, in this file or another. */
	readonly go = (note: Pick<SliceNote, 'otherPath' | 'otherSide' | 'otherLine'>) =>
		this.#of().onjump?.(note.otherPath, { side: note.otherSide, line: note.otherLine, end: note.otherLine });
}

export const partKey = ({ part }: DiffPart) => (part.case === 'hunk' ? part.value.key : `g${part.value?.gap}`);
/** The crumb's text, its kind word split off so it can take the keyword tint. */
export const crumbWords = (c: Crumb) =>
	c.keyword && c.crumb.startsWith(`${c.keyword} `) ? [c.keyword, c.crumb.slice(c.keyword.length + 1)] : ['', c.crumb];
export const changesRead = (n: number) => `${n.toLocaleString()} ${n === 1 ? 'change' : 'changes'} read before`;
export const lines = (n: number) => `${n.toLocaleString()} ${n === 1 ? 'line' : 'lines'}`;
