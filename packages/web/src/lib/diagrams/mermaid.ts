/** Mermaid diagrams in markdown fences (ported from the donor's lib/mermaid.ts). Mermaid puts a fence's CSS and HTML in
 * its document while it draws, before anything can sanitize them, so each diagram is drawn in a sandboxed frame of its
 * own (frame.ts), one at a time. */
import DOMPurify from 'dompurify';
import { framePage, scriptNonce } from './frame.ts';

let pending: Promise<unknown> = Promise.resolve();

/** Runs in the frame, after Mermaid's own script, with `chart` and `config` set. */
const DRAW = String.raw`
(async () => {
	mermaid.initialize(config);
	// What the parser keeps of an image: a flowchart shape's img and a sequence actor's icon. Refused with a message, as
	// the frame's policy would only leave them out. Read as parsed: the text can hide them in escapes.
	const { db } = await mermaid.mermaidAPI.getDiagramFromText(chart);
	const shapes = [...(db.getVertices?.().values() ?? [])];
	const actors = [...(db.getActors?.().values() ?? [])];
	// An actor's @name icon is a symbol in the page, not a request.
	const loads = (icon) => icon && !icon.trim().startsWith('@');
	if (shapes.some((v) => v.img) || actors.some((a) => loads(a.properties?.icon))) {
		throw new Error('Use a self-contained Mermaid diagram; images are disabled.');
	}
	return (await mermaid.render('anvil-mermaid', chart)).svg;
})().then(
	(svg) => parent.postMessage({ svg }, '*'),
	(e) => parent.postMessage({ error: String(e?.message ?? e) }, '*')
);`;

async function draw(chart: string, config: object): Promise<string> {
	const { default: library } = await import('mermaid/dist/mermaid.min.js?raw');
	const nonce = scriptNonce();
	const script = (code: string) => `<script nonce="${nonce}">${code}</script>`;
	const inputs = JSON.stringify({ chart, config }).replaceAll('<', '\\u003c');
	const frame = document.createElement('iframe');
	frame.setAttribute('sandbox', 'allow-scripts');
	frame.inert = true;
	// Laid out at the window's size, as Mermaid measures its labels and some diagrams take the width they are given.
	frame.className = 'pointer-events-none fixed inset-0 size-full border-0 opacity-0';
	// In the library these are in strings and patterns only; as they are, they could end the script early.
	const safeLibrary = library.replace(/<(?=!--|\/script)/gi, '\\x3c');
	frame.srcdoc = framePage(`<body style="margin:0">${script(safeLibrary)}${script(`const { chart, config } = ${inputs};${DRAW}`)}`, nonce);

	let receive: ((event: MessageEvent) => void) | undefined;
	let timer: ReturnType<typeof setTimeout> | undefined;
	try {
		return await new Promise<string>((resolve, reject) => {
			receive = (event) => {
				if (event.source !== frame.contentWindow) return;
				const data = event.data as { svg?: unknown; error?: unknown } | null;
				if (typeof data?.svg === 'string') resolve(data.svg);
				else if (typeof data?.error === 'string') reject(new Error(data.error));
			};
			window.addEventListener('message', receive);
			timer = setTimeout(() => reject(new Error('Diagram rendering took too long.')), 20000);
			document.body.append(frame);
		});
	} finally {
		clearTimeout(timer);
		if (receive) window.removeEventListener('message', receive);
		frame.remove();
	}
}

export function renderMermaid(chart: string, dark: boolean): Promise<string> {
	const rendered = pending.then(async () => {
		const svg = await draw(chart, {
			startOnLoad: false,
			theme: dark ? 'dark' : 'default',
			securityLevel: 'strict',
			suppressErrorRendering: true,
			// Labels are HTML: nothing in them may load. `secure` keeps a fence's own config from replacing this; `style` is
			// Mermaid's default here.
			dompurifyConfig: {
				FORBID_TAGS: ['style', 'img', 'image', 'feimage'],
				FORBID_ATTR: ['src', 'srcset', 'poster', 'background']
			},
			secure: ['dompurifyConfig'],
			themeVariables: { fontSize: '14px', fontFamily: 'ui-sans-serif, system-ui, -apple-system, sans-serif' }
		});
		// Strict mode sanitizes labels; this second pass bounds the whole SVG. Flowchart labels are HTML in foreignObject.
		// Its CSS stays, so the SVG is only ever shown in a frame.
		return DOMPurify.sanitize(svg, {
			USE_PROFILES: { svg: true, svgFilters: true, html: true },
			ADD_TAGS: ['style', 'foreignObject'],
			// Without this, DOMPurify drops every HTML element under an SVG parent, so each label's box comes out empty.
			HTML_INTEGRATION_POINTS: { foreignobject: true },
			FORBID_TAGS: ['script', 'a', 'animate', 'set']
		});
	});
	pending = rendered.catch(() => undefined);
	return rendered;
}
