/** Draws ```d2 and ```mermaid fences inside rendered markdown (G8). The server renders them as
 * `<pre><code class="language-d2">`; this attachment, on every `.anvil-markdown`, swaps each for a drawn diagram,
 * again whenever the HTML inside changes (a chat reply streams in). The fence's `<pre>` keeps its code, hidden.
 */
import { mount, unmount } from 'svelte';
import FenceDiagram from './FenceDiagram.svelte';

const LANGS = ['d2', 'mermaid'] as const;

export function fences(root: HTMLElement) {
	const mounted = new Map<HTMLElement, ReturnType<typeof mount>>();
	const scan = () => {
		for (const code of root.querySelectorAll<HTMLElement>('pre > code[class*="language-"]')) {
			const lang = LANGS.find((l) => code.classList.contains(`language-${l}`));
			const pre = code.parentElement;
			if (!lang || !pre || pre.dataset.diagram) continue;
			// The diagram goes inside the fence's own <pre>: `{@html}` removes the nodes it inserted when the HTML changes,
			// so a node swapped in at the edge of that range would outlive it.
			pre.dataset.diagram = lang;
			code.hidden = true;
			const host = document.createElement('div');
			pre.append(host);
			mounted.set(host, mount(FenceDiagram, { target: host, props: { lang, source: (code.textContent ?? '').trimEnd() } }));
		}
		// Hosts the HTML replaced are gone: their diagrams end.
		for (const [host, app] of mounted) {
			if (!root.contains(host)) {
				void unmount(app);
				mounted.delete(host);
			}
		}
	};
	scan();
	const observer = new MutationObserver(scan);
	observer.observe(root, { childList: true, subtree: true });
	return () => {
		observer.disconnect();
		for (const app of mounted.values()) void unmount(app);
	};
}
