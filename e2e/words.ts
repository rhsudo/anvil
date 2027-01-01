// What a page says of Forgejo: every text, title, label and placeholder under `within`, folded parts and shadow roots too.
// Not the paths of a repository's own CI files, which run with no Forgejo.
import type { Locator } from '@playwright/test';

export const forgejoWords = (within: Locator) =>
	within.evaluateAll((roots) => {
		const said: string[] = [];
		const look = (node: Node) => {
			if (node instanceof Element) {
				if (/^(script|style|template)$/i.test(node.tagName)) return;
				for (const name of ['title', 'aria-label', 'placeholder', 'alt']) said.push(node.getAttribute(name) ?? '');
				if (node.shadowRoot) look(node.shadowRoot);
			} else if (node instanceof Text) said.push(node.data);
			node.childNodes.forEach(look);
		};
		roots.forEach(look);
		return said.filter((s) => /forgejo/i.test(s.replace(/\.forgejo\/(workflows|Dockerfile)\b/g, '')));
	});
