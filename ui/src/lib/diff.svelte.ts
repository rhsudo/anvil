// The diff renderer (@pierre/diffs, as the donor uses) and the reader's diff appearance.
import { FileDiff, processFile, type FileDiffOptions } from '@pierre/diffs';
import type { Attachment } from 'svelte/attachments';
import { HERE_CSS } from '#lib/here.ts';

export type Layout = 'unified' | 'split';

const KEY = 'anvil-diff-appearance';

function load(): { layout: Layout; wrap: boolean } {
	try {
		const saved = JSON.parse(localStorage.getItem(KEY) ?? '{}') as { layout?: unknown; wrap?: unknown };
		return { layout: saved.layout === 'split' ? 'split' : 'unified', wrap: saved.wrap === true };
	} catch {
		return { layout: 'unified', wrap: false };
	}
}

/** View preferences, not domain state: kept in the browser, as the donor's defaults (unified, no wrap). */
export const appearance = $state(load());

export function saveAppearance() {
	localStorage.setItem(KEY, JSON.stringify(appearance));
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
}

/** Renders one slice's patch into the element, and cleans up when the slice or its options change. */
export function slice(view: SliceView): Attachment<HTMLElement> {
	return (node) => {
		const diff = processFile(view.patch);
		if (!diff) {
			node.textContent = 'This part of the diff could not be read.';
			return;
		}
		diff.name = view.name;
		if (view.prevName) diff.prevName = view.prevName;
		// Pierre drops the empty side of a new or deleted file; in split view the reader wants it, blank.
		if (view.layout === 'split') diff.type = 'change';
		const options: FileDiffOptions<undefined, undefined> = {
			// shortcut: one built-in theme; the donor's theme picker and contrast pass come with settings.
			theme: 'pierre-dark',
			themeType: 'dark',
			diffStyle: view.layout,
			overflow: view.wrap ? 'wrap' : 'scroll',
			disableFileHeader: true,
			hunkSeparators: 'simple',
			unsafeCSS: CHANGES_CSS + HERE_CSS,
			// Pending until the rows are drawn: Pierre draws nothing until its highlighter has loaded.
			onPostRender: (container, _, phase) => {
				if (phase !== 'unmount' && container.shadowRoot?.querySelector('[data-line]')) node.removeAttribute('data-pending');
				if (phase !== 'unmount') node.dispatchEvent(new Event('slicerender', { bubbles: true }));
			}
		};
		node.setAttribute('data-pending', '');
		const rendered = new FileDiff(options);
		rendered.render({ fileDiff: diff, containerWrapper: node });
		return () => rendered.cleanUp();
	};
}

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
		for (const codes of all) for (const code of codes) code.style.removeProperty('--hunk-width');
		const widths: number[] = [];
		for (const codes of all) codes.forEach((code, i) => (widths[i] = Math.max(widths[i] ?? 0, code.scrollWidth)));
		syncing = true;
		for (const codes of all)
			codes.forEach((code, i) => {
				code.style.setProperty('--hunk-width', `${widths[i]}px`);
				if (left[i] !== undefined) code.scrollLeft = left[i];
			});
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
	// Each slice says when Pierre has drawn it (`slice`); a slice off screen has no layout until it comes into view.
	node.addEventListener('slicerender', bind);
	node.addEventListener('contentvisibilityautostatechange', align, true);
	bind();
	return () => {
		node.removeEventListener('slicerender', bind);
		node.removeEventListener('contentvisibilityautostatechange', align, true);
		for (const root of roots) root.removeEventListener('scroll', onScroll, true);
	};
};

