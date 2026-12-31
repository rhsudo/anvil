// The diff renderer (@pierre/diffs, as the donor uses) and the reader's diff appearance.
import {
	CodeView,
	FileDiff,
	getFiletypeFromFileName,
	getHighlighterIfLoaded,
	parseDiffFromFile,
	preloadHighlighter,
	processFile,
	type CodeViewItem,
	type DiffLineAnnotation,
	type FileDiffOptions,
	type ParseDiffOptions
} from '@pierre/diffs';
import { mount, unmount, type Component } from 'svelte';
import type { Attachment } from 'svelte/attachments';
import { KEYS, QUIET_DEFAULT, readAppearance, type Layout, type Quiet } from '#lib/appearance.ts';
import { HERE_CSS, rowKeys } from '#lib/here.ts';
import LineComments from '#lib/LineComments.svelte';
import { commentable, open as openComposer, type Spot } from '#lib/comments.svelte.ts';

/** View preferences, not domain state: kept in the browser. The desktop's, and the phone's own. */
export const appearance = $state(readAppearance(localStorage.getItem(KEYS.desktop), 'desktop'));
export const phoneAppearance = $state(readAppearance(localStorage.getItem(KEYS.phone), 'phone'));

const QUIET_OFF: Quiet = { whitespace: false, formatting: false, comments: false, imports: false, sortedImports: false };
const hiding = (q: Quiet) => Object.values(q).some(Boolean);
let lastQuiet: Quiet | undefined;
/** The donor's `w`: with any quiet change hidden, show them all (remembering the choice); else restore it, or the
 * defaults. */
export function toggleQuiet() {
	if (hiding(appearance.quiet)) {
		lastQuiet = { ...appearance.quiet };
		appearance.quiet = { ...QUIET_OFF };
	} else appearance.quiet = { ...(lastQuiet ?? QUIET_DEFAULT) };
	saveAppearance();
}

export function saveAppearance() {
	localStorage.setItem(KEYS.desktop, JSON.stringify(appearance));
}
export function savePhoneAppearance() {
	localStorage.setItem(KEYS.phone, JSON.stringify(phoneAppearance));
}

/**
 * From the donor's ChangesDiff: each slice scrolls sideways only when its lines overflow, with a thin scrollbar, and
 * otherwise ends with the padding it starts with. Where one slice of a long hunk meets the next, both drop that padding
 * (`--slice-top` / `--slice-bottom` set to 0 on the slice), and only the last slice shows a scrollbar
 * (`--slice-scrollbar`), so the hunk reads as one block.
 */
const CHANGES_CSS = `[data-code] {
  overflow-x: auto;
  scrollbar-gutter: auto;
  scrollbar-width: var(--slice-scrollbar, thin);
  padding-top: var(--slice-top, var(--diffs-gap-block, var(--diffs-gap-fallback)));
  padding-bottom: var(--slice-bottom, var(--diffs-gap-block, var(--diffs-gap-fallback)));
}
/* Quiet changes and moved lines (the donor's ChangesDiff): in a hunk that also changes code, the quiet lines the reader
   hides, and the lines a move carried over unchanged, keep their text and lose most of their change colour, so the
   code change reads first. */
[data-line][data-noise-line], [data-column-number][data-noise-line] {
  background-image: linear-gradient(color-mix(in srgb, var(--diffs-bg) 62%, transparent), color-mix(in srgb, var(--diffs-bg) 62%, transparent));
}
[data-noise-line] [data-diff-span] { background-color: transparent; }
[data-line][data-moved-line], [data-column-number][data-moved-line] {
  background-image: linear-gradient(color-mix(in srgb, var(--diffs-bg) 70%, transparent), color-mix(in srgb, var(--diffs-bg) 70%, transparent));
}
[data-moved-line] [data-diff-span] { background-color: transparent; }
/* The lines a comment on several covers (an AI finding on lines 4–9, one being written): a steady amber band and gutter bar. */
[data-line][data-draft-range], [data-column-number][data-draft-range] {
  background-image: linear-gradient(rgb(245 158 11 / 12%), rgb(245 158 11 / 12%));
}
[data-column-number][data-draft-range] { box-shadow: inset 3px 0 0 rgb(245 158 11 / 70%); }
/* As wide as the hunk's widest slice in this column (sharedScroll), so every slice scrolls as far. */
[data-code]::after {
  content: '';
  grid-column: 1 / -1;
  width: var(--hunk-width, 0px);
  height: 0;
}`;

export interface SliceView {
	patch: string;
	/** The file's path names the language. */
	name: string;
	prevName?: string;
	layout: Layout;
	wrap: boolean;
	// Strings, compared by value: a response that changes none of them keeps the rendered slice.
	/** Lines to dim, space-separated, as `a12` (new line 12) or `b7` (old line 7): quiet ones, and ones a move carried
	 * over unchanged. */
	quiet?: string;
	moved?: string;
	/** What changed inside its lines, space-separated, as `DiffHunk.token_marks` writes them. */
	marks?: string;
	/** Notes under a line (a move's "Moved from …"), as JSON `SliceNote[]`; `go` follows one's link. */
	notes?: string;
	go?: (note: SliceNote) => void;
	/** The PR's diff takes comments (not a commit's). `gutter`: a "+" there opens the composer on a line that takes one;
	 * `tap`: a tap on any line does, and the composer says when the line takes none. */
	comments?: 'gutter' | 'tap';
	/** Draws a line's comments; else LineComments.svelte does. */
	under?: Component<{ spot: Spot }>;
	/** Its lines with threads, drafts or the composer under them, as `after:12 before:3` (`comments.svelte.ts` `spotsIn`). */
	spots?: string;
	/** Its lines that comments on several lines cover, as `a4 a5 b7` (`comments.svelte.ts` `rangesIn`). */
	ranged?: string;
}

/** What sits under a line: a move note, or the line's comments. */
type Annotation = SliceNote | { spot: string };

/** The lines a slice's patch shows, as `after:12` and `before:3`. */
export function sliceLines(patch: string): string[] {
	const out: string[] = [];
	let [before, after] = [0, 0];
	for (const line of patch.split('\n')) {
		const header = /^@@ -(\d+)(?:,\d+)? \+(\d+)/.exec(line);
		if (header) [before, after] = [Number(header[1]), Number(header[2])];
		// The `---`/`+++` file header comes before any hunk: not a line (a whole-file draft has line 0).
		else if (!after && !before) continue;
		else if (line[0] === '+') out.push(`after:${after++}`);
		else if (line[0] === '-') out.push(`before:${before++}`);
		else if (line[0] === ' ') out.push(`after:${after++}`, `before:${before++}`);
	}
	return out;
}

/** The marks of these lines alone (`sliceLines`), as one string. */
export function marksIn(marks: string[], rows: string[]): string {
	if (!marks.length) return '';
	// eslint-disable-next-line svelte/prefer-svelte-reactivity -- built and read here, never changed
	const lines = new Set(rows.map((r) => r.replace('after:', 'a').replace('before:', 'b')));
	return marks.filter((m) => lines.has(m.slice(0, m.indexOf(':')))).join(' ');
}

export interface SliceNote {
	side: string;
	line: number;
	text: string;
	title: string;
	otherPath: string;
	otherSide: string;
	otherLine: number;
}

/** Marks a slice's rows whose key (`a12`, `b7`) is listed, with `attribute`. */
function markRows(root: ShadowRoot, keys: string | undefined, attribute: string) {
	for (const el of root.querySelectorAll(`[${attribute}]`)) el.removeAttribute(attribute);
	if (!keys) return;
	const wanted = new Set(keys.split(' '));
	for (const row of root.querySelectorAll('[data-line]')) {
		if (!rowKeys(row).some((k) => wanted.has(k))) continue;
		row.setAttribute(attribute, '');
		const index = row.getAttribute('data-line-index');
		const column = row.closest('[data-code]') ?? root;
		if (index) column.querySelector(`[data-column-number][data-line-index="${index}"]`)?.setAttribute(attribute, '');
	}
}

/** Puts the server's marks on the changed lines that have them, in place of the renderer's word marks and as the same
 * element, so they look and dim as those do. A line of another length is not the text that was compared: it keeps the
 * renderer's. */
function paintMarks(root: ShadowRoot, marks: string | undefined) {
	if (!marks) return;
	const byLine = new Map(marks.split(' ').map((m) => [m.slice(0, m.indexOf(':')), m]));
	for (const row of root.querySelectorAll('[data-line-type^="change-"][data-line]')) {
		const mark = byLine.get(rowKeys(row)[0]);
		if (!mark) continue;
		const [, length, spans] = mark.split(':');
		if (row.textContent.replace(/\r?\n$/, '').length !== Number(length)) continue;
		for (const own of row.querySelectorAll('[data-diff-span]')) own.replaceWith(...own.childNodes);
		// From the last, so the columns before it stay true.
		for (const span of spans ? spans.split(',').reverse() : []) {
			const [start, end] = span.split('-').map(Number);
			const range = document.createRange();
			range.setStart(...textAt(row, start, true));
			range.setEnd(...textAt(row, end));
			const wrapper = document.createElement('span');
			wrapper.dataset.diffSpan = '';
			// A token cut in two keeps its colour on both sides.
			wrapper.append(range.extractContents());
			range.insertNode(wrapper);
		}
	}
}

/** The text node and offset at a column of a line; where two nodes meet, the end of the first, or with `next` the start
 * of the second. */
function textAt(row: Element, column: number, next = false): [Text, number] {
	const walker = document.createTreeWalker(row, NodeFilter.SHOW_TEXT);
	let node = walker.nextNode() as Text;
	while (column > node.length || (next && column === node.length)) {
		column -= node.length;
		node = walker.nextNode() as Text;
	}
	return [node, column];
}

/** A move note's row, under its line: the text, and its place as a link to the other end. */
function noteElement(note: SliceNote, go?: (note: SliceNote) => void): HTMLElement {
	const el = document.createElement('div');
	el.className = 'px-3 py-0.5 font-sans text-[length:var(--type-caption)] text-[#a9b4c2] bg-[#2d333b]/60';
	el.title = note.title;
	el.dataset.testid = 'move-note';
	if (go && note.otherPath) {
		const link = document.createElement('button');
		link.type = 'button';
		link.className = 'text-left hover:text-[#c5ccd6] hover:underline';
		link.textContent = `⇄ ${note.text}`;
		link.addEventListener('click', () => go(note));
		el.append(link);
	} else el.textContent = `⇄ ${note.text}`;
	return el;
}

const THEME = 'pierre-dark';

/** A slice render waiting its turn, with the languages it highlights in. */
interface Waiting {
	langs: string[];
	/** Its highlighter has loaded, or failed to: draw it either way. */
	ready?: boolean;
	render: () => void;
}
/** Slice renders waiting their turn, in the order they attached. */
const waiting: Waiting[] = [];
/** How long one turn of renders may hold the main thread. A click waits for it, one slice more, and the layout of what
 * it drew, which in Safari's engine takes several times as long. */
const TURN_MS = 25;
let scheduled = false;

function schedule() {
	if (scheduled) return;
	scheduled = true;
	setTimeout(drain);
}

function drain() {
	scheduled = false;
	const start = performance.now();
	try {
		while (waiting.length && performance.now() - start < TURN_MS) {
			const next = waiting[0];
			// Drawn before its highlighter has its languages, Pierre redraws every such slice in one task once it has
			// them: load them first, so each slice draws once, in its turn.
			if (!next.ready && !getHighlighterIfLoaded({ theme: THEME, langs: next.langs })) {
				scheduled = true;
				void preloadHighlighter({ themes: [THEME], langs: ['text', ...next.langs] })
					.catch(() => {})
					.finally(() => {
						next.ready = true;
						scheduled = false;
						schedule();
					});
				return;
			}
			waiting.shift();
			next.render();
		}
	} finally {
		// Even after a slice that threw: the rest still draw.
		if (waiting.length) schedule();
	}
}

/** Runs `render` in a later task, a few at a time, so a big diff never blocks input; the cleanup drops it if still waiting. */
function later(names: string[], render: () => void): () => void {
	const langs = [...new Set(names.map((name) => getFiletypeFromFileName(name)))];
	const item: Waiting = { langs, render };
	waiting.push(item);
	schedule();
	return () => {
		const at = waiting.indexOf(item);
		if (at >= 0) waiting.splice(at, 1);
	};
}

/**
 * Renders one slice's patch into the element, and cleans up when the slice or its options change. Each slice renders
 * in its own turn (`later`): rendered all at once, a 3,000-line file held the main thread for seconds, and a click
 * (leaving the PR) waited for it.
 */
export function slice(view: SliceView): Attachment<HTMLElement> {
	return (node) => {
		node.setAttribute('data-pending', '');
		let cleanup: (() => void) | undefined;
		const cancel = later([view.prevName ?? view.name, view.name], () => (cleanup = draw(view, node)));
		return () => {
			cancel();
			cleanup?.();
		};
	};
}

function draw(view: SliceView, node: HTMLElement): (() => void) | undefined {
	const diff = processFile(view.patch);
	if (!diff) {
		node.removeAttribute('data-pending');
		node.textContent = 'This part of the diff could not be read.';
		return;
	}
	diff.name = view.name;
	if (view.prevName) diff.prevName = view.prevName;
	// A new or deleted file has one side: Pierre shows it full width, in split view too (as the donor does).
	const mounted: ReturnType<typeof mount>[] = [];
	const options: FileDiffOptions<Annotation, undefined> = {
		// shortcut: one built-in theme; the donor's theme picker and contrast pass come with settings.
		theme: THEME,
		themeType: 'dark',
		diffStyle: view.layout,
		overflow: view.wrap ? 'wrap' : 'scroll',
		disableFileHeader: true,
		hunkSeparators: 'simple',
		unsafeCSS: CHANGES_CSS + HERE_CSS,
		renderAnnotation: (annotation) => {
			const m = annotation.metadata;
			if (!m) return undefined;
			if (!('spot' in m)) return noteElement(m, view.go);
			const el = document.createElement('div');
			const [side, line] = m.spot.split(':');
			mounted.push(mount(view.under ?? LineComments, { target: el, props: { spot: { path: view.name, side, line: Number(line) } } }));
			return el;
		},
		...(view.comments === 'tap' && {
			onLineClick: ({ lineNumber, annotationSide, lineElement }) => {
				// A tap while text is selected drops the selection, and no more.
				if (getSelection()?.type === 'Range') return;
				openComposer({ path: view.name, side: annotationSide === 'deletions' ? 'before' : 'after', line: lineNumber, quote: lineElement.textContent.trimEnd(), body: '' });
			}
		}),
		...(view.comments === 'gutter' && {
			enableGutterUtility: true,
			onGutterUtilityClick: (range) => {
				const spot = { path: view.name, side: range.side === 'deletions' ? 'before' : 'after', line: range.end };
				if (commentable(spot)) openComposer({ ...spot, body: '' });
			}
		}),
		// Pending until the rows are drawn: Pierre draws nothing until its highlighter has loaded.
		onPostRender: (container, _, phase) => {
			if (phase !== 'unmount' && container.shadowRoot?.querySelector('[data-line]')) node.removeAttribute('data-pending');
			if (phase !== 'unmount' && container.shadowRoot) {
				paintMarks(container.shadowRoot, view.marks);
				markRows(container.shadowRoot, view.quiet, 'data-noise-line');
				markRows(container.shadowRoot, view.moved, 'data-moved-line');
				markRows(container.shadowRoot, view.ranged, 'data-draft-range');
			}
			if (phase !== 'unmount') node.dispatchEvent(new Event('slicerender', { bubbles: true }));
		}
	};
	const rendered = new FileDiff(options);
	const notes = view.notes ? (JSON.parse(view.notes) as SliceNote[]) : [];
	const side = (s: string) => (s === 'before' ? ('deletions' as const) : ('additions' as const));
	const lineAnnotations: DiffLineAnnotation<Annotation>[] = notes.map((metadata) => ({
		side: side(metadata.side),
		lineNumber: metadata.line,
		metadata
	}));
	for (const spot of view.spots ? view.spots.split(' ') : []) {
		const [s, line] = spot.split(':');
		lineAnnotations.push({ side: side(s), lineNumber: Number(line), metadata: { spot } });
	}
	rendered.render({ fileDiff: diff, containerWrapper: node, lineAnnotations });
	return () => {
		rendered.cleanUp();
		for (const m of mounted) void unmount(m);
	};
}

/** Draws `item` in an element that scrolls, only the lines near the ones that show; `line` is brought to its middle and marked. */
function viewer(name: string, wrap: boolean, item: () => CodeViewItem<undefined>, line = 0): Attachment<HTMLElement> {
	return (node) => {
		node.setAttribute('data-pending', '');
		const view = new CodeView({
			theme: THEME,
			themeType: 'dark',
			diffStyle: 'unified',
			overflow: wrap ? 'wrap' : 'scroll',
			disableFileHeader: true,
			hunkSeparators: 'simple',
			onPostRender: (container: HTMLElement) => {
				if (container.shadowRoot?.querySelector('[data-line]')) node.removeAttribute('data-pending');
			}
		});
		const cancel = later([name], () => {
			try {
				const shown = item();
				view.setup(node);
				view.setItems([shown]);
				if (!line) return;
				view.setSelectedLines({ id: shown.id, range: { start: line, end: line } });
				view.scrollTo({ type: 'line', id: shown.id, lineNumber: line, align: 'center', behavior: 'instant' });
			} catch (e) {
				console.error('Anvil: a file was not drawn:', e);
				node.removeAttribute('data-pending');
				node.textContent = 'This could not be drawn here.';
			}
		});
		return () => {
			cancel();
			view.cleanUp();
			node.replaceChildren();
		};
	};
}

/** A whole file, coloured, with its lines numbered. */
export const wholeFile = ({ name, text, wrap, line = 0 }: { name: string; text: string; wrap: boolean; line?: number }) =>
	// A line past the end is the last one: an address may be older than the file.
	viewer(name, wrap, () => ({ id: name, type: 'file', file: { name, contents: text } }), Math.min(line, text.split('\n').length));

/** Two versions of a file as one diff: `old`'s lines as taken out, `text`'s as put in. */
export const versions = ({ name, old, text, wrap }: { name: string; old: string; text: string; wrap: boolean }) =>
	viewer(name, wrap, () => {
		// Two long texts with nothing in common would take minutes. jsdiff stops at its own limit, which Pierre's type leaves
		// out; then this says so, and the reader has each of them beside it.
		const options = { context: 3, timeout: 2000 } as ParseDiffOptions;
		const sides = [{ name, contents: old }, { name, contents: text }] as const;
		try {
			return { id: name, type: 'diff', fileDiff: parseDiffFromFile(...sides, options, true) };
		} catch {
			return { id: name, type: 'file', file: { name, contents: 'These versions are too different to compare here. Look at each of them.' } };
		}
	});

/**
 * The slices of one long hunk scroll sideways as one block: each slice is its own Pierre diff with its own scrolling
 * columns (one, or two side by side), so a scroll in a column moves the same column of every slice, and each column is
 * made as wide as the widest of them, so none stops short. A slice that comes into view takes the current position.
 */
export const sharedScroll: Attachment<HTMLElement> = (node) => {
	const left: number[] = [];
	let syncing = false;
	const roots: ShadowRoot[] = [];
	/** Each slice's scrolling columns, in order. */
	const columns = () =>
		[...node.children].map((slice) =>
			[...slice.querySelectorAll('*')].flatMap((el) =>
				el.shadowRoot ? [...el.shadowRoot.querySelectorAll<HTMLElement>('[data-code]')] : []
			)
		);
	const align = () => {
		const all = columns();
		// One slice has none to line up with, only a position to keep: each align lays the page out, seconds over 600 files.
		if (all.length < 2 && !left.length) return;
		// Dropping the width clamps scrollLeft to 0: keep where each column is, even a scroll whose event hasn't come yet.
		const at = all.map((codes) => codes.map((code, i) => left[i] ?? code.scrollLeft));
		for (const codes of all) for (const code of codes) code.style.removeProperty('--hunk-width');
		const widths: number[] = [];
		for (const codes of all) codes.forEach((code, i) => (widths[i] = Math.max(widths[i] ?? 0, code.scrollWidth)));
		syncing = true;
		all.forEach((codes, s) =>
			codes.forEach((code, i) => {
				code.style.setProperty('--hunk-width', `${widths[i]}px`);
				code.scrollLeft = at[s][i];
			})
		);
		syncing = false;
	};
	const onScroll = (e: Event) => {
		const code = e.target as HTMLElement;
		if (syncing || !code.matches?.('[data-code]')) return;
		const at = columns().map((codes) => codes.indexOf(code)).find((i) => i >= 0);
		if (at === undefined) return;
		left[at] = code.scrollLeft;
		syncing = true;
		for (const codes of columns()) if (codes[at] && codes[at] !== code) codes[at].scrollLeft = code.scrollLeft;
		syncing = false;
	};
	const bind = () => {
		for (const el of node.querySelectorAll('*'))
			if (el.shadowRoot && !roots.includes(el.shadowRoot)) {
				roots.push(el.shadowRoot);
				el.shadowRoot.addEventListener('scroll', onScroll, true);
			}
		align();
	};
	// Each align measures every slice of the hunk, and slices draw one task at a time: align once the hunk's own
	// slices have all drawn, at most once a frame.
	let frame = 0;
	const soon = () => {
		if (!node.querySelector('[data-pending]')) frame ||= requestAnimationFrame(() => ((frame = 0), bind()));
	};
	// Each slice says when Pierre has drawn it (`slice`); a slice off screen has no layout until it comes into view.
	// Only one coming into view: each align lays the page out, and a tab with 600 files says of each that it is out of view.
	const shown = (e: Event) => void ((e as ContentVisibilityAutoStateChangeEvent).skipped || align());
	node.addEventListener('slicerender', soon);
	node.addEventListener('contentvisibilityautostatechange', shown, true);
	bind();
	return () => {
		cancelAnimationFrame(frame);
		node.removeEventListener('slicerender', soon);
		node.removeEventListener('contentvisibilityautostatechange', shown, true);
		for (const root of roots) root.removeEventListener('scroll', onScroll, true);
	};
};

