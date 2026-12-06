<script lang="ts">
	// The window: a sidebar and a main column (tab strip, screen) over a status bar. It fills its container (the host
	// gives it the window's height), so the storybook can frame it under its own header. The caller supplies the chrome;
	// this component only owns the grid, so a screen fills exactly the space left.
	import type { Snippet } from 'svelte';

	let {
		sidebar,
		tabs,
		status,
		children
	}: { sidebar: Snippet; tabs?: Snippet; status?: Snippet; children: Snippet } = $props();
</script>

<div class="grid h-full grid-rows-[minmax(0,1fr)_var(--ds-status-h)] overflow-hidden bg-background text-foreground">
	<div class="grid min-h-0 grid-cols-[auto_minmax(0,1fr)]">
		{@render sidebar()}
		<main class="grid min-h-0 min-w-0 grid-rows-[auto_minmax(0,1fr)]">
			{#if tabs}{@render tabs()}{/if}
			<div class="grid min-h-0 min-w-0">{@render children()}</div>
		</main>
	</div>
	{#if status}{@render status()}{/if}
</div>
