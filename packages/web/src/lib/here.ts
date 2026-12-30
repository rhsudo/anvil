/**
 * "You are here", from the donor's `lib/diff-here.ts`: after a crumb's jump, the definition's rows take a blue band
 * that blooms on its signature and fades over `HERE_MS`, with a bar on the gutter's edge. Visual only: each band is a
 * pseudo-element under its row's text, and marking writes attributes alone.
 *
 * Ported in part: new-side rows only. Not ported: gap bars inside a section, `reapplyHere` across re-renders, the steady "written" mark (G13),
 * Explanation targets (G7).
 */

export const HERE_MS = 2000;

const BAND = '47 85 212';
const ROWS = '[data-line]';
const GUTTERS = '[data-column-number]';
/** Keyframes in two copies (`-a`, `-b`): marking again switches copy, which restarts the animation in the same task. */
const keyframes = (name: string, peak: number, settled: number, extra: (stage: 'start' | 'pour' | 'hold' | 'end') => string) =>
	['a', 'b'].map((copy) => keyframe(`${name}-${copy}`, peak, settled, extra)).join('\n');
const keyframe = (name: string, peak: number, settled: number, extra: (stage: 'start' | 'pour' | 'hold' | 'end') => string) => `@keyframes ${name} {
  0% { background-color: rgb(${BAND} / ${peak}%); ${extra('start')} animation-timing-function: cubic-bezier(0.16, 1, 0.3, 1); }
  14% { background-color: rgb(${BAND} / ${peak}%); ${extra('pour')} animation-timing-function: cubic-bezier(0.33, 0, 0.2, 1); }
  38% { background-color: rgb(${BAND} / ${settled}%); ${extra('hold')} }
  72% { background-color: rgb(${BAND} / ${settled}%); ${extra('hold')} animation-timing-function: cubic-bezier(0.4, 0, 0.6, 1); }
  100% { background-color: rgb(${BAND} / 0%); ${extra('end')} }
}`;
const pour = (stage: string) => (stage === 'start' ? 'transform: scaleX(0);' : 'transform: scaleX(1);');
const bar = (stage: string) =>
	stage === 'end' ? 'box-shadow: inset 3px 0 0 rgb(155 184 255 / 0%);' : 'box-shadow: inset 3px 0 0 var(--code-ring, #9bb8ff);';
const none = () => '';

/**
 * The band's CSS, for a diff's shadow root. `data-here` is `a` or `b` (which copy of the keyframes runs);
 * `data-here-part=body` marks the rest of a section, more softly than its signature.
 */
export const HERE_CSS = `
${ROWS}[data-here], ${GUTTERS}[data-here] { isolation: isolate; position: relative; }
${ROWS}[data-here]::after, ${GUTTERS}[data-here]::after {
  content: ''; position: absolute; inset: 0; z-index: -1; pointer-events: none;
  background-color: rgb(${BAND} / 0%); animation-duration: ${HERE_MS}ms; animation-fill-mode: forwards; animation-timing-function: linear;
}
${ROWS}[data-here]::after { transform-origin: 0 50%; }
${ROWS}[data-here=a]::after { animation-name: anvil-here-band-a; }
${ROWS}[data-here=b]::after { animation-name: anvil-here-band-b; }
${ROWS}[data-here=a][data-here-part=body]::after { animation-name: anvil-here-body-a; }
${ROWS}[data-here=b][data-here-part=body]::after { animation-name: anvil-here-body-b; }
${GUTTERS}[data-here=a]::after { animation-name: anvil-here-gutter-a; }
${GUTTERS}[data-here=b]::after { animation-name: anvil-here-gutter-b; }
${GUTTERS}[data-here=a][data-here-part=body]::after { animation-name: anvil-here-gutter-body-a; }
${GUTTERS}[data-here=b][data-here-part=body]::after { animation-name: anvil-here-gutter-body-b; }
${GUTTERS}[data-here]:not([data-here-part=body]) { color: var(--code-ring, #9bb8ff); }
${keyframes('anvil-here-band', 38, 22, pour)}
${keyframes('anvil-here-body', 18, 12, none)}
${keyframes('anvil-here-gutter', 38, 22, bar)}
${keyframes('anvil-here-gutter-body', 18, 12, bar)}
@media (prefers-reduced-motion: reduce) {
  ${ROWS}[data-here]::after, ${GUTTERS}[data-here]::after { animation: none; transform: none; background-color: rgb(${BAND} / 22%); }
  /* The attribute twice outweighs the body's keyframes above, so the section's band stays still too. */
  ${ROWS}[data-here][data-here][data-here-part=body]::after, ${GUTTERS}[data-here][data-here][data-here-part=body]::after { animation: none; background-color: rgb(${BAND} / 12%); }
  ${GUTTERS}[data-here]::after { box-shadow: inset 3px 0 0 var(--code-ring, #9bb8ff); }
}`;

let marked: Element[] = [];
let timer: ReturnType<typeof setTimeout> | undefined;
let copy: 'a' | 'b' = 'b';

function clear() {
	for (const element of marked) {
		element.removeAttribute('data-here');
		element.removeAttribute('data-here-part');
	}
	marked = [];
	clearTimeout(timer);
}

/** New-side rows and their gutter cells inside `host`'s rendered diffs, by line number. */
function rows(host: Element): { line: number; row: Element; gutter?: Element }[] {
	const found: { line: number; row: Element; gutter?: Element }[] = [];
	for (const container of host.querySelectorAll('diffs-container')) {
		const root = container.shadowRoot;
		if (!root) continue;
		for (const row of root.querySelectorAll('[data-line]')) {
			// The old side's rows (deletions, and the left column of a split) are numbered in old lines.
			if (row.closest('[data-deletions]') || /deletion/.test(row.getAttribute('data-line-type') ?? '')) continue;
			const line = Number(row.getAttribute('data-line'));
			const index = row.getAttribute('data-line-index');
			const column = row.closest('[data-additions]') ?? root;
			const gutter = index ? (column.querySelector(`[data-column-number][data-line-index="${index}"]`) ?? undefined) : undefined;
			found.push({ line, row, gutter });
		}
	}
	return found;
}

/** A file's place in the Changes tab. */
export const anchor = (path: string) => `file-${encodeURIComponent(path)}`;

/** The code of one line of a file, as its diff shows it; none when it isn't drawn. In a unified diff, a line both sides have
 * carries its old number beside the new one. */
export function lineText(path: string, side: string, line: number): string | undefined {
	for (const container of document.getElementById(anchor(path))?.querySelectorAll('diffs-container') ?? [])
		for (const row of container.shadowRoot?.querySelectorAll('[data-line]') ?? []) if (rowKeys(row).includes(`${side === 'before' ? 'b' : 'a'}${line}`)) return row.textContent.trimEnd();
}

/** The lines a row shows, as `a12` (new line 12) and `b7` (old line 7). */
export function rowKeys(row: Element): string[] {
	const [line, other] = [row.getAttribute('data-line'), row.getAttribute('data-alt-line')];
	if (row.closest('[data-deletions]') || /deletion/.test(row.getAttribute('data-line-type') ?? '')) return [`b${line}`];
	return other && !row.closest('[data-additions]') ? [`a${line}`, `b${other}`] : [`a${line}`];
}

/** Marks rows with the current copy of the band; a row already marked keeps its place in the animation. */
function paint(hits: { line: number; row: Element; gutter?: Element }[], signatureEnd: number) {
	for (const { line, row, gutter } of hits) {
		for (const element of gutter ? [row, gutter] : [row]) {
			if (element.hasAttribute('data-here')) continue;
			element.setAttribute('data-here', copy);
			if (line > signatureEnd) element.setAttribute('data-here-part', 'body');
			marked.push(element);
		}
	}
}

/**
 * Marks new lines `start`–`end` inside `host` (the signature, `start`–`signatureEnd`, blooms) and scrolls the first
 * into view. False when none of them has rendered yet, so the caller can try again after the next render.
 */
export function markSection(host: Element, start: number, end: number, signatureEnd = start): boolean {
	const hits = rows(host).filter((r) => r.line >= start && r.line <= end);
	if (!hits.length) return false;
	clear();
	copy = copy === 'a' ? 'b' : 'a';
	paint(hits, signatureEnd);
	// Scroll down to the row only: left to itself the browser also scrolls a long line's code sideways (by the
	// gutter's width in split), hiding where the lines start.
	const code = hits[0].row.closest('[data-code]');
	const left = code?.scrollLeft ?? 0;
	hits[0].row.scrollIntoView({ block: 'center' });
	if (code) code.scrollLeft = left;
	timer = setTimeout(clear, HERE_MS);
	return true;
}

/** Rows still to come in `host`: a slice waiting its turn to draw, or a diff waiting for its parts. */
const drawing = (host: Element) => !!host.querySelector('[data-pending], [aria-busy="true"]:not(button)');
/** Stops the last jump's wait for its rows: a new jump replaces it. */
let stopWaiting: (() => void) | undefined;

/**
 * markSection for a jump. Diffs draw a slice at a time, so while `section` is still drawing, each slice that draws
 * rows in the range adds them to the mark, until the section has drawn or another jump comes.
 * False when nothing is marked yet: the caller scrolls to the section meanwhile.
 */
export function markJump(section: Element, start: number, end: number): boolean {
	stopWaiting?.();
	let shown = markSection(section, start, end);
	if (!drawing(section)) return shown;
	const retry = (e: Event) => {
		const hits = e.target instanceof Element ? rows(e.target).filter((r) => r.line >= start && r.line <= end) : [];
		// The first rows to draw mark and scroll; later ones join that mark (no scroll, no restart), unless it has faded.
		if (hits.length && !shown) shown = markSection(section, start, end);
		else if (hits.length && marked.length) paint(hits, start);
		if (!drawing(section)) stop();
	};
	const stop = () => {
		section.removeEventListener('slicerender', retry);
		clearTimeout(limit);
		stopWaiting = undefined;
	};
	section.addEventListener('slicerender', retry);
	// shortcut: a jump gives up after 10 s of drawing; a PR that takes longer marks only what had drawn by then.
	const limit = setTimeout(stop, 10_000);
	stopWaiting = stop;
	return shown;
}
