<script lang="ts">
	// The window: a full-width title bar (a corner as wide as the open sidebar, then the tab strip) over the sidebar and
	// the screen, over a status bar. The bar keeps its shape when the sidebar collapses to its rail. The caller fills the
	// corner (in the app, room for the traffic lights before the brand). It fills its
	// container (the host gives it the window's height), so the storybook can frame it under its own header.
	// Without `bars` the screen has the window to itself (a phone's layout draws its own around the page); the screen stays
	// mounted when that changes.
	import type { Snippet } from 'svelte';
	import { corner as cornerClass } from '../classes.ts';

	let {
		sidebar,
		corner,
		tabs,
		status,
		bars = true,
		children
	}: { sidebar: Snippet; corner?: Snippet; tabs?: Snippet; status?: Snippet; bars?: boolean; children: Snippet } = $props();
</script>

<!-- Relative, so an absolute element with no other positioned ancestor (an sr-only table deep in a scrolled page)
     is placed and clipped here, never below the window where it would make the window scroll. -->
<div
	class="relative grid h-full overflow-hidden bg-background text-foreground {bars
		? 'grid-cols-[auto_minmax(0,1fr)] grid-rows-[var(--ds-bar-h)_minmax(0,1fr)_var(--ds-status-h)]'
		: 'grid-cols-[minmax(0,1fr)] grid-rows-[minmax(0,1fr)]'}"
>
	{#if bars}
		<!-- The window's drag region in the app, with the tab strip beside it. -->
		<div class="col-span-2 flex min-w-0">
			<div class={cornerClass} data-tauri-drag-region>{#if corner}{@render corner()}{/if}</div>
			<div class="min-w-0 flex-1">{#if tabs}{@render tabs()}{/if}</div>
		</div>
		<div class="row-start-2 grid min-h-0">{@render sidebar()}</div>
	{/if}
	<main class="{bars ? 'row-start-2' : ''} grid min-h-0 min-w-0">{@render children()}</main>
	{#if bars}<div class="col-span-2 min-w-0">{#if status}{@render status()}{/if}</div>{/if}
</div>
