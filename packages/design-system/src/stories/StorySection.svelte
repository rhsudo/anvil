<script lang="ts">
	// A gallery section: a title, a sentence on what it is for, and a bordered stage holding the live component.
	import type { Snippet } from 'svelte';

	let {
		title,
		note,
		children
	}: { title: string; note?: string; children: Snippet } = $props();
</script>

<section class="flex flex-col gap-3 border-b border-border pb-8">
	<header class="flex flex-col gap-1">
		<h2 class="m-0 font-sans text-[15px] font-semibold leading-tight">{title}</h2>
		{#if note}<p class="m-0 max-w-[70ch] font-sans text-[12px] leading-[1.5] text-muted-foreground">{note}</p>{/if}
	</header>
	<div class="rounded-[var(--ds-radius)] border border-border bg-background p-4">
		{@render children()}
	</div>
</section>
