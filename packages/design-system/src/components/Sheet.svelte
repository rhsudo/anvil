<script lang="ts">
	// A modal sheet: a mono title, a scrolling body, a footer with the actions. Native <dialog>, so Escape and the
	// backdrop work without extra code; the caller binds `open`.
	import { sheet, sheetBody, sheetFoot, sheetHead, sheetTitle } from '../classes.ts';
	import type { Snippet } from 'svelte';

	let {
		open = $bindable(false),
		title,
		label,
		wide = false,
		children,
		footer
	}: {
		open?: boolean;
		title?: string;
		label?: string;
		wide?: boolean;
		children: Snippet;
		footer?: Snippet;
	} = $props();

	let dialog = $state<HTMLDialogElement>();

	$effect(() => {
		if (!dialog) return;
		if (open && !dialog.open) dialog.showModal();
		else if (!open && dialog.open) dialog.close();
	});
</script>

<dialog
	bind:this={dialog}
	class="{sheet} {wide ? 'w-[min(720px,calc(100vw-32px))]' : ''}"
	aria-label={label ?? title}
	onclose={() => (open = false)}
	oncancel={(event) => {
		event.preventDefault();
		open = false;
	}}
>
	{#if title}
		<div class={sheetHead}>
			<h2 class={sheetTitle}>{title}</h2>
			<span class="flex-1"></span>
		</div>
	{/if}
	<div class={sheetBody}>{@render children()}</div>
	{#if footer}
		<div class={sheetFoot}>{@render footer()}</div>
	{/if}
</dialog>
