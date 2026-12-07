/** Mermaid diagrams in markdown fences (ported from the donor's lib/mermaid.ts). Mermaid owns global configuration,
 * so theme setup and rendering are serialized: diagrams rendered together cannot inherit another's theme. */
import DOMPurify from 'dompurify';

let pending: Promise<unknown> = Promise.resolve();
let nextId = 0;

export function renderMermaid(chart: string, dark: boolean): Promise<string> {
	const rendered = pending.then(async () => {
		const { default: mermaid } = await import('mermaid');
		mermaid.initialize({
			startOnLoad: false,
			theme: dark ? 'dark' : 'default',
			securityLevel: 'strict',
			suppressErrorRendering: true,
			themeVariables: { fontSize: '14px', fontFamily: 'ui-sans-serif, system-ui, -apple-system, sans-serif' }
		});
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
