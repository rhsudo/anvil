// A comment's place in a proposal's rendered text, for both layouts: made from a range, and found again to be marked.
import type { Annotation } from '../annotations.ts';

/** The words commented on, and where they are in the body's own text (`textsOf`). */
export type Quote = { text: string; offset: number; length: number };

/** The body's own text, without what `fences` adds to it (a drawn diagram, a copy button), which comes and goes. */
function textsOf(body: HTMLElement): Text[] {
	const nodes: Text[] = [];
	const own = (node: Node) => (node instanceof Element && node.matches('[data-diagram] > div, [data-copy] > div') ? NodeFilter.FILTER_REJECT : NodeFilter.FILTER_ACCEPT);
	const walk = document.createTreeWalker(body, NodeFilter.SHOW_TEXT | NodeFilter.SHOW_ELEMENT, own);
	while (walk.nextNode()) if (walk.currentNode instanceof Text) nodes.push(walk.currentNode);
	return nodes;
}

/** How much of the body's text comes before a point in it. */
function placeOf(body: HTMLElement, node: Node, offset: number): number {
	const before = document.createRange();
	before.setStart(body, 0);
	before.setEnd(node, offset);
	return textsOf(body).reduce((n, t) => n + (t === node ? offset : before.comparePoint(t, 0) === 0 ? t.length : 0), 0);
}

/** `range`'s place in `body`. `text` is the selection's (with line breaks between blocks): what the agent is quoted. */
export function quoteOf(body: HTMLElement, range: Range, text: string): Quote {
	const offset = placeOf(body, range.startContainer, range.startOffset);
	return { text, offset, length: placeOf(body, range.endContainer, range.endOffset) - offset };
}

/** The part of the body around `target` (a paragraph, a list item without the list in it, a heading, a table or a code
 * block), as if the reader had selected it. */
export function blockQuote(body: HTMLElement, target: Element): Quote | undefined {
	const block = target.closest('p, li, h1, h2, h3, h4, h5, h6, table, pre');
	const selection = getSelection();
	if (!block || !body.contains(block) || !selection) return;
	const range = document.createRange();
	range.selectNodeContents(block.querySelector(':scope > code') && block.matches('pre') ? block.firstElementChild! : block);
	const inner = block.matches('li') && block.querySelector('ul, ol');
	if (inner) range.setEndBefore(inner);
	selection.removeAllRanges();
	selection.addRange(range);
	const text = selection.toString().trim();
	selection.removeAllRanges();
	return text ? quoteOf(body, range, text) : undefined;
}

/** The comment's text in the rendered proposal, found by its offset in the body's text. */
export function rangeOf(body: HTMLElement | undefined, a: Annotation): Range[] {
	if (!body) return [];
	const nodes = textsOf(body);
	const at = (pos: number): [Text, number] | undefined => {
		for (const n of nodes) {
			if (pos >= 0 && pos <= n.length) return [n, pos];
			pos -= n.length;
		}
	};
	const start = at(a.offset);
	const end = at(a.offset + (a.length ?? a.originalText.length));
	if (!start || !end) return [];
	const r = document.createRange();
	r.setStart(...start);
	r.setEnd(...end);
	return [r];
}

/** Marks each comment's text with the CSS Custom Highlight API, leaving the rendered HTML as is; returns its undo. */
export function highlight(body: HTMLElement | undefined, annotations: Annotation[]) {
	if (!body || typeof CSS === 'undefined' || !('highlights' in CSS)) return;
	CSS.highlights.set('anvil-annotation', new Highlight(...annotations.flatMap((a) => rangeOf(body, a))));
	return () => CSS.highlights.delete('anvil-annotation');
}
