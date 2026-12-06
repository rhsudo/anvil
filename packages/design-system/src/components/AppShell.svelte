<script lang="ts">
	// The window: a full-width title bar (a corner, then the tab strip) over the sidebar and the screen, over a status
	// bar. The corner and the sidebar share one column, so the tabs start where the screen does, collapsed or not. In
	// the app the corner is left empty for the traffic lights; the caller decides what goes in it. It fills its
	// container (the host gives it the window's height), so the storybook can frame it under its own header.
	import type { Snippet } from 'svelte';
	import { corner as cornerClass } from '../classes.ts';

	let {
		sidebar,
		corner,
		tabs,
		status,
		children
	}: { sidebar: Snippet; corner?: Snippet; tabs?: Snippet; status?: Snippet; children: Snippet } = $props();
</script>

<div
	class="grid h-full grid-cols-[auto_minmax(0,1fr)] grid-rows-[var(--ds-bar-h)_minmax(0,1fr)_var(--ds-status-h)] overflow-hidden bg-background text-foreground"
>
	<!-- The window's drag region in the app, with the tab strip beside it. -->
	<div class={cornerClass} data-tauri-drag-region>{#if corner}{@render corner()}{/if}</div>
	<div class="min-w-0">{#if tabs}{@render tabs()}{/if}</div>
	<div class="row-start-2 grid min-h-0">{@render sidebar()}</div>
	<main class="row-start-2 grid min-h-0 min-w-0">{@render children()}</main>
	<div class="col-span-2 min-w-0">{#if status}{@render status()}{/if}</div>
</div>
