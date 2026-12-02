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
 * otherwise ends with the padding it starts with.
 */
const CHANGES_CSS = `[data-code] {
  overflow-x: auto;
  scrollbar-gutter: auto;
  scrollbar-width: thin;
  padding-bottom: var(--diffs-gap-block, var(--diffs-gap-fallback));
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
			}
		};
		node.setAttribute('data-pending', '');
		const rendered = new FileDiff(options);
		rendered.render({ fileDiff: diff, containerWrapper: node });
		return () => rendered.cleanUp();
	};
}
