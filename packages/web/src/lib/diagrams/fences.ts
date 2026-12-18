/** Draws ```d2 and ```mermaid fences inside rendered markdown (G8), and gives every other code block a copy button
 * for its code, as documentation does. The server renders them as
 * `<pre><code class="language-d2">`; this attachment, on every `.anvil-markdown`, swaps each for a drawn diagram,
 * again whenever the HTML inside changes (a chat reply streams in). The fence's `<pre>` keeps its code, hidden.
 */
import { mount, unmount } from 'svelte';
import { CopyButton } from '@anvil/design-system';
import FenceDiagram from './FenceDiagram.svelte';

const LANGS = ['d2', 'mermaid'] as const;

export function fences(root: HTMLElement) {
	const mounted = new Map<HTMLElement, ReturnType<typeof mount>>();
	const scan = () => {
		for (const code of root.querySelectorAll<HTMLElement>('pre > code')) {
			const lang = LANGS.find((l) => code.classList.contains(`language-${l}`));
			const pre = code.parentElement;
			if (!pre || pre.dataset.diagram || pre.dataset.copy) continue;
			if (!lang) {
				// Inside the <pre>, for the same reason as a diagram below.
				pre.dataset.copy = 'code';
				pre.classList.add('group/code', 'relative');
				const host = document.createElement('div');
				pre.append(host);
				const text = () => (code.textContent ?? '').trimEnd();
				const props = { text, label: 'Copy code', class: 'absolute top-1.5 right-1.5 opacity-0 group-hover/code:opacity-100 focus-visible:opacity-100' };
				mounted.set(host, mount(CopyButton, { target: host, props }));
				continue;
			}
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
