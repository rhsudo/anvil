<script lang="ts">
	// One row of a list, edge to edge: a link with `href`, a button with `onclick`, else plain. `right` holds a tag or a
	// time; it holds something to tap only in a plain row.
	import Icon from '../components/Icon.svelte';
	import { toneText } from '../classes.ts';
	import type { Snippet } from 'svelte';
	import type { IconName, Tone } from '../types.ts';
	import { dot as dotClass, row, rowSub, rowText, rowTitle } from './classes.ts';

	let {
		title,
		sub,
		href,
		onclick,
		icon,
		dot,
		tone,
		one = false,
		disabled = false,
		right
	}: {
		title: string;
		sub?: string;
		href?: string;
		onclick?: (event: MouseEvent) => void;
		icon?: IconName;
		/** A state's dot; `sub` or `right` says the state in words. */
		dot?: Tone;
		/** The title's colour: `danger` for an action that takes something away. */
		tone?: Tone;
		/** A row of one line, centred. */
		one?: boolean;
		/** A button's: off while another action runs. */
		disabled?: boolean;
		right?: Snippet;
	} = $props();
</script>

{#snippet content()}
	{#if icon}<Icon name={icon} size={22} class="text-muted-foreground" />{/if}
	{#if dot}<span class="{dotClass(one)} {toneText(dot)}"></span>{/if}
	<span class={rowText}>
		<span class="{rowTitle} {tone ? toneText(tone) : ''}">{title}</span>
		{#if sub}<span class={rowSub}>{sub}</span>{/if}
	</span>
	{@render right?.()}
{/snippet}

{#if href}
	<a class={row(one)} {href} {onclick}>{@render content()}</a>
{:else if onclick}
	<button type="button" class={row(one)} {disabled} {onclick}>{@render content()}</button>
{:else}
	<div class={row(one)}>{@render content()}</div>
{/if}
