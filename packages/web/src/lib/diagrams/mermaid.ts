/** Mermaid diagrams in markdown fences (ported from the donor's lib/mermaid.ts). Mermaid owns global configuration,
 * so theme setup and rendering are serialized: diagrams rendered together cannot inherit another's theme. */
import DOMPurify from 'dompurify';

let pending: Promise<unknown> = Promise.resolve();
let nextId = 0;

/** What the parser keeps of an image: a flowchart shape's `img` and a sequence actor's `icon`. */
type ImageDb = {
	getVertices?: () => Map<string, { img?: unknown }>;
	getActors?: () => Map<string, { properties?: { icon?: string } }>;
};

/** Mermaid requests these while it draws, so they are refused before. Read as parsed: the text can hide them in escapes. */
function refuseImages(db: ImageDb) {
	const shapes = [...(db.getVertices?.().values() ?? [])];
	const actors = [...(db.getActors?.().values() ?? [])];
	// An actor's `@name` icon is a symbol in the page, not a request.
	const loads = (icon?: string) => icon && !icon.trim().startsWith('@');
	if (shapes.some((v) => v.img) || actors.some((a) => loads(a.properties?.icon))) {
		throw new Error('Use a self-contained Mermaid diagram; images are disabled.');
	}
}

export function renderMermaid(chart: string, dark: boolean): Promise<string> {
	const rendered = pending.then(async () => {
		const { default: mermaid } = await import('mermaid');
		mermaid.initialize({
			startOnLoad: false,
			theme: dark ? 'dark' : 'default',
			securityLevel: 'strict',
			suppressErrorRendering: true,
			// Labels are HTML, put in the page as Mermaid draws: nothing in them may load. `secure` keeps a fence's own
			// config from replacing this; `style` is Mermaid's default here.
			dompurifyConfig: {
				FORBID_TAGS: ['style', 'img', 'image', 'feimage'],
				FORBID_ATTR: ['src', 'srcset', 'poster', 'background']
			},
			secure: ['dompurifyConfig'],
			themeVariables: { fontSize: '14px', fontFamily: 'ui-sans-serif, system-ui, -apple-system, sans-serif' }
		});
		refuseImages((await mermaid.mermaidAPI.getDiagramFromText(chart)).db as ImageDb);
		const { svg } = await mermaid.render(`anvil-mermaid-${++nextId}`, chart);
		// Strict mode sanitizes labels; this second pass bounds the whole SVG. Flowchart labels are HTML in foreignObject.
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
