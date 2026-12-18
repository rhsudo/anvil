<script lang="ts">
	// A pane's 26px header: a quiet caption, an optional count, and tools at the right edge; `lead` goes before the caption.
	import { paneCount, paneTitle } from '../classes.ts';
	import type { Snippet } from 'svelte';

	let {
		title,
		count,
		lead,
		children
	}: { title: string; count?: string | number; lead?: Snippet; children?: Snippet } = $props();
</script>

<div class={paneTitle}>
	{#if lead}{@render lead()}{/if}
	<span>{title}</span>
	{#if count !== undefined}<span class={paneCount}>{count}</span>{/if}
	<span class="flex-1"></span>
	{#if children}{@render children()}{/if}
</div>
