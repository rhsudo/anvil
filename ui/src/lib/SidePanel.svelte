<!--
	A panel beside a review (G14): a header saying what its content knows, and the content. It hosts the worktree's
	chat now; a terminal session on the same workspace could take its place later without reshaping the page. Its
	width is kept in the browser.
-->
<script lang="ts">
	import type { Snippet } from 'svelte';
	import { btn, toolbar } from '@anvil/design-system';

	let {
		title,
		heading,
		header,
		children,
		onclose,
		widthKey = 'anvil.sidePanel.width',
		closeLabel = 'Close',
		testid = 'side-panel',
		flush = false
	}: {
		title: string;
		/** In place of the title: a control that names what the panel shows (the dock's session switcher). */
		heading?: Snippet;
		header?: Snippet;
		children: Snippet;
		onclose: () => void;
		widthKey?: string;
		closeLabel?: string;
		testid?: string;
		/** The content runs to the panel's left and bottom edges (a terminal); the title and header keep their inset. */
		flush?: boolean;
	} = $props();

	// svelte-ignore state_referenced_locally
	const KEY = widthKey;
	let width = $state(Number(globalThis.localStorage?.getItem(KEY)) || 420);

	/** Drags the left edge: wider to the left, kept between 280 px and 70% of the window. */
	function resize(e: PointerEvent) {
		const start = e.clientX;
		const from = width;
		const move = (m: PointerEvent) => (width = Math.min(Math.max(from + start - m.clientX, 280), innerWidth * 0.7));
		const up = () => {
			removeEventListener('pointermove', move);
			removeEventListener('pointerup', up);
			localStorage.setItem(KEY, String(Math.round(width)));
		};
		addEventListener('pointermove', move);
		addEventListener('pointerup', up);
	}
</script>

<aside class="relative flex min-h-0 shrink-0 flex-col border-l {flush ? '' : 'gap-2 pb-4 pl-4'}" style:width="{width}px" aria-label={title} data-testid={testid}>
	<!-- svelte-ignore a11y_no_static_element_interactions -->
	<div class="absolute inset-y-0 -left-1 w-2 cursor-col-resize" onpointerdown={resize} title="Drag to resize"></div>
	<!-- Flush, the panel heads like a page: the toolbar, then a pane title row (Local's). -->
	<div class={flush ? toolbar : 'flex items-center gap-2'}>
		{#if heading}{@render heading()}{:else}<h2 class="font-semibold">{title}</h2>{/if}
		<button type="button" class="{btn('ghost')} ml-auto" onclick={onclose} aria-label="{closeLabel} {title}">✕</button>
	</div>
	{#if header}<div class={flush ? 'flex flex-col gap-1 border-b border-[var(--ds-line)] bg-background px-2.5 empty:hidden [&>*]:min-h-[25px]' : 'flex flex-col gap-2'}>{@render header()}</div>{/if}
	<div class="flex min-h-0 flex-1 flex-col">{@render children()}</div>
</aside>
