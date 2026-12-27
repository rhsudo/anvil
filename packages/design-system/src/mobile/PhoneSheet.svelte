<script lang="ts">
	// A sheet from the bottom of the screen. Native <dialog>, as the desktop's Sheet: it holds the focus and gives it back.
	// The caller binds `open`; its Close button, a tap beside it and Escape close it.
	import Icon from '../components/Icon.svelte';
	import type { Snippet } from 'svelte';
	import { iconBtn, sheet, sheetBody, sheetDialog, sheetHead, sheetTitle } from './classes.ts';

	let {
		open = $bindable(false),
		title,
		flush = false,
		children
	}: {
		open?: boolean;
		title: string;
		/** Its rows run edge to edge. */
		flush?: boolean;
		children: Snippet;
	} = $props();

	let dialog = $state<HTMLDialogElement>();

	$effect(() => {
		if (!dialog) return;
		if (open && !dialog.open) dialog.showModal();
		else if (!open && dialog.open) dialog.close();
	});
</script>

<!-- The sheet covers its dialog, so a click on the dialog itself is one on the backdrop. -->
<dialog
	bind:this={dialog}
	class="{sheet} {sheetDialog}"
	aria-label={title}
	onclose={() => (open = false)}
	oncancel={(event) => {
		event.preventDefault();
		open = false;
	}}
	onclick={(event) => {
		if (event.target === dialog) open = false;
	}}
>
	<div class={sheetHead}>
		<h2 class={sheetTitle}>{title}</h2>
		<button type="button" class={iconBtn} aria-label="Close" onclick={() => (open = false)}><Icon name="close" size={22} /></button>
	</div>
	<div class={sheetBody(flush)}>{@render children()}</div>
</dialog>
