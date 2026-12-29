<!-- A Markdown file as it reads, for both layouts. A link or picture of the repository opens in Files. -->
<script lang="ts">
	import { fences } from '#lib/diagrams/fences.ts';
	import type { FilesPage } from './state.svelte.ts';
	import { linked } from './words.ts';

	let { page }: { page: FilesPage } = $props();

	function inFiles(node: HTMLElement) {
		for (const a of node.querySelectorAll('a')) {
			const to = linked(page.root, page.file, a.getAttribute('href') ?? '');
			if (!to) continue;
			a.href = to;
			a.removeAttribute('target');
		}
		// Files shows no picture yet, so its name leads to it.
		for (const img of node.querySelectorAll('img')) {
			const src = img.getAttribute('src') ?? '';
			const to = linked(page.root, page.file, src);
			const name = document.createElement(to && !img.closest('a') ? 'a' : 'span');
			if (name instanceof HTMLAnchorElement && to) {
				name.href = to;
				// Often alone on its line: tall enough to tap.
				name.className = 'inline-flex min-h-11 items-center';
			}
			name.textContent = `Image: ${img.alt || src}`;
			img.replaceWith(name);
		}
	}
</script>

<div class="min-h-0 flex-1 overflow-y-auto" data-testid="formatted">
	{#key page.contents?.html}
		<div {@attach fences} {@attach inFiles} class="anvil-markdown max-w-[var(--measure-prose)] px-4 py-3 font-sans [overflow-wrap:anywhere]">
			<!-- eslint-disable-next-line svelte/no-at-html-tags -- sanitized on the server (crates/core/src/markdown.rs) -->
			{@html page.contents?.html ?? ''}
		</div>
	{/key}
</div>
