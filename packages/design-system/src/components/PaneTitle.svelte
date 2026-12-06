<script lang="ts">
	// A pane's 26px header: a mono caption, an optional count, and tools at the right edge.
	import { paneCount, paneTitle } from '../classes.ts';
	import type { Snippet } from 'svelte';

	let {
		title,
		count,
		children
	}: { title: string; count?: string | number; children?: Snippet } = $props();
</script>

<div class={paneTitle}>
	<span>{title}</span>
	{#if count !== undefined}<span class={paneCount}>{count}</span>{/if}
	<span class="flex-1"></span>
	{#if children}{@render children()}{/if}
</div>
