<script lang="ts">
	// Nothing here yet: a title, one sentence, and at most one action.
	import { emptyBox, emptyText, emptyTitle } from '../classes.ts';
	import type { Snippet } from 'svelte';

	let {
		title,
		text,
		children
	}: { title: string; text?: string; children?: Snippet } = $props();
</script>

<div class={emptyBox}>
	<h2 class={emptyTitle}>{title}</h2>
	{#if text}<p class={emptyText}>{text}</p>{/if}
	{#if children}<div class="mt-2">{@render children()}</div>{/if}
</div>
