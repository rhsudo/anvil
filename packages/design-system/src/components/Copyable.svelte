<script lang="ts">
	// A read-only block of text with a copy button in its top-right corner, shown on hover or focus. It copies `text`
	// (the section's Markdown as written); without one, the words shown.
	import type { Snippet } from 'svelte';
	import CopyButton from './CopyButton.svelte';

	let { text, label = 'Copy', class: className = '', children }: { text?: string; label?: string; class?: string; children: Snippet } = $props();

	let box = $state<HTMLElement>();
</script>

<div class="group/copy relative {className}" bind:this={box}>
	{@render children()}
	<CopyButton
		{label}
		text={() => text ?? box?.innerText ?? ''}
		class="absolute top-1.5 right-1.5 opacity-0 group-focus-within/copy:opacity-100 group-hover/copy:opacity-100"
	/>
</div>
