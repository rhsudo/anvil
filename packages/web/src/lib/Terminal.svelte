<!--
	One terminal session's screen (agent terminals), as a computer draws it: `TerminalView` in a box. Anvil keeps the
	screen, so opening this view (again, or in a second tab) starts from the screen as it is. Opening or focusing it tells
	Anvil the reader has looked (the attention badge). While another view was used last, the session has that one's size.
-->
<script lang="ts">
	import '@xterm/xterm/css/xterm.css';
	import { onMount, untrack } from 'svelte';
	import { TerminalView } from './terminal/view.svelte.ts';

	let {
		id,
		flush = false,
		shown = true
	}: {
		id: string;
		/** Edge to edge, square corners: the view fills its page. */
		flush?: boolean;
		/** On screen. A view drawn but hidden (a console tab not shown) connects, and tells Anvil the reader looked, once shown. */
		shown?: boolean;
	} = $props();

	let box: HTMLDivElement;
	// A view is its session's for good: the pages key it by the session.
	const view = new TerminalView(untrack(() => id));
	onMount(() => view.mount(box));
	let wasShown = false;
	$effect(() => {
		if (shown && !wasShown) view.wake();
		wasShown = shown;
	});
</script>

<!-- min-w-0: beside a panel it must shrink below the width xterm was fitted to. -->
<div class="relative flex min-h-0 min-w-0 flex-1 flex-col gap-1">
	<div bind:this={box} class="min-h-0 flex-1 bg-black p-1 {view.elsewhere ? 'overflow-auto' : 'overflow-hidden'} {flush ? '' : 'rounded-md'}" data-testid="terminal"></div>
	{#if view.elsewhere}
		<!-- Over the terminal, not beside it: it must not change the room the session is offered. -->
		<button
			type="button"
			class="absolute inset-x-0 bottom-0 border-t border-[var(--ds-line)] bg-background px-3 py-1.5 text-left text-[length:var(--type-caption)] text-muted-foreground hover:text-foreground"
			onclick={() => view.wake()}>This session fits another screen. Click to fit it here.</button
		>
	{/if}
	{#if view.pointed}
		<!-- As a browser's: a link's label may say anything. -->
		<p class="pointer-events-none absolute bottom-0 left-0 z-10 max-w-full border border-border bg-background px-2 py-1 text-[length:var(--type-caption)] text-foreground [overflow-wrap:anywhere]" data-testid="link-address">{view.pointed}</p>
	{/if}
	{#if view.closed}<p role="status" class="text-[length:var(--type-caption)] text-muted-foreground">{view.closed}</p>{/if}
	{#if view.copyFailed}<p role="alert" class="text-[length:var(--type-caption)] text-[var(--ds-danger)]">Could not copy. Hold Option, drag over the text, then press ⌘C.</p>{/if}
</div>
