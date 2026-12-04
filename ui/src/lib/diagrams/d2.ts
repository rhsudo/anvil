/** D2 diagrams in markdown fences, rendered in the browser. Ported from the donor's lib/d2.ts: a lazily loaded wasm
 * engine, one job at a time, a 20 s deadline, a bounded cache, and DOMPurify on the SVG. Left out: the slide-only
 * frame alignment, entity tagging and layout stabilization (`d2-presentation`, `d2-layout`). */
import type { D2, Diagram } from '@d2lang/d2';
import DOMPurify from 'dompurify';
import { D2_ICON_NAMES, d2IconData } from './d2-icons.ts';
import { compileD2Source } from './d2-compile.ts';

export interface D2Frame {
	id: string;
	name: string;
	svg: string;
}

let engine: Promise<D2> | undefined;
let pending: Promise<unknown> = Promise.resolve();
const cache = new Map<string, Promise<D2Frame[]>>();
let salt = 0;

function getEngine() {
	engine ??= import('@d2lang/d2')
		.then(({ D2 }) => new D2())
		.catch((error: unknown) => {
			engine = undefined;
			throw error;
		});
	return engine;
}

const iconURLs = new Set(D2_ICON_NAMES.flatMap((name) => [d2IconData(name, false), d2IconData(name, true)]));

function cleanSVG(svg: string) {
	const clean = DOMPurify.sanitize(svg, {
		USE_PROFILES: { svg: true, svgFilters: true },
		FORBID_TAGS: ['foreignObject', 'a', 'script', 'animate', 'set'],
		ADD_TAGS: ['style']
	});
	const root = new DOMParser().parseFromString(clean, 'image/svg+xml').documentElement;
	// Icons are bundled data, never network requests from a diagram.
	for (const el of root.querySelectorAll('[href], [*|href]')) {
		for (const attr of [...el.attributes]) {
			if (attr.localName === 'href' && !attr.value.startsWith('#') && !iconURLs.has(attr.value)) el.removeAttributeNode(attr);
		}
	}
	root.setAttribute('preserveAspectRatio', 'xMidYMid meet');
	return new XMLSerializer().serializeToString(root);
}

async function render(source: string, dark: boolean): Promise<D2Frame[]> {
	const d2 = await getEngine();
	const compiled = await compileD2Source(d2, source, dark);
	const { diagram } = compiled;
	const nested = [...(diagram.steps ?? []), ...(diagram.scenarios ?? [])].some((b) => b && (b.steps?.length || b.scenarios?.length || b.layers?.length));
	if (diagram.layers?.length || nested) throw new Error('Use top-level steps or scenarios for this diagram. Nested boards and layers are not supported.');
	const boards: { id: string; board: Diagram }[] = [
		{ id: 'overview', board: diagram },
		...(diagram.steps ?? []).flatMap((board) => (board ? [{ id: `steps.${board.name}`, board }] : [])),
		...(diagram.scenarios ?? []).flatMap((board) => (board ? [{ id: `scenarios.${board.name}`, board }] : []))
	].filter(({ board }) => !board.isFolderOnly);
	if (boards.length > 12) throw new Error('Use at most 12 walkthrough frames.');
	const frames: D2Frame[] = [];
	for (const { id, board } of boards) {
		const svg = await d2.render(board, {
			...compiled.renderOptions,
			// Playback is the page's, not source-configured SVG autoplay.
			animateInterval: 0,
			target: undefined,
			ascii: false,
			darkThemeID: undefined,
			sketch: false,
			themeID: dark ? 201 : 0,
			pad: 24,
			noXMLTag: true,
			salt: `anvil-${++salt}`
		});
		frames.push({ id, name: board.name || 'Overview', svg: cleanSVG(svg) });
	}
	return frames;
}

/** The diagram's frames (the overview, then its steps and scenarios); a source that does not compile rejects with
 * the parser's message. */
export function renderD2(source: string, dark: boolean): Promise<D2Frame[]> {
	const key = JSON.stringify([source, dark]);
	const cached = cache.get(key);
	if (cached) return cached;
	const job = pending.then(() => {
		let timer: ReturnType<typeof setTimeout> | undefined;
		return Promise.race([
			render(source, dark),
			new Promise<never>((_, reject) => {
				timer = setTimeout(() => {
					// A stuck engine is dropped; the next diagram loads a fresh one.
					engine = undefined;
					reject(new Error('Diagram rendering took too long.'));
				}, 20000);
			})
		]).finally(() => clearTimeout(timer));
	});
	pending = job.catch(() => undefined);
	cache.set(key, job);
	if (cache.size > 24) cache.delete(cache.keys().next().value as string);
	job.catch(() => cache.delete(key));
	return job;
}
