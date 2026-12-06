<script lang="ts">
	// A state word in mono caps. A tone carries a word, never colour alone.
	import { pill } from '../classes.ts';
	import type { Tone } from '../types.ts';
	import type { Snippet } from 'svelte';

	let {
		tone = 'muted',
		title,
		label,
		children
	}: { tone?: Tone; title?: string; label?: string; children?: Snippet } = $props();
</script>

<span class={pill(tone)} {title} aria-label={label}>
	{#if children}{@render children()}{/if}
</span>
