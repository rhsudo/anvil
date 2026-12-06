<script lang="ts">
	// Every screen's actions in one 36px line: title, a mono subtitle, then controls pushed to the right.
	import { toolbar, toolbarSpacer, toolbarSub, toolbarTitle } from '../classes.ts';
	import type { Snippet } from 'svelte';

	let {
		title,
		sub,
		children
	}: { title: string; sub?: string; children?: Snippet } = $props();
</script>

<div class={toolbar}>
	<h1 class={toolbarTitle}>{title}</h1>
	{#if sub}<span class={toolbarSub}>{sub}</span>{/if}
	<span class={toolbarSpacer}></span>
	{#if children}{@render children()}{/if}
</div>
