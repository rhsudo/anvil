<script lang="ts">
	// A 26px chrome button: mono, uppercase, tracked. One primary per screen; everything else is secondary or ghost.
	import { btn } from '../classes.ts';
	import type { ButtonVariant } from '../types.ts';
	import type { Snippet } from 'svelte';

	let {
		variant = 'default',
		type = 'button',
		disabled = false,
		pressed,
		title,
		ariaLabel,
		onclick,
		children
	}: {
		variant?: ButtonVariant;
		type?: 'button' | 'submit' | 'reset';
		disabled?: boolean;
		/** Present makes the button a toggle (aria-pressed). */
		pressed?: boolean;
		title?: string;
		ariaLabel?: string;
		onclick?: (event: MouseEvent) => void;
		children: Snippet;
	} = $props();
</script>

<button
	{type}
	{disabled}
	{title}
	aria-label={ariaLabel}
	aria-pressed={pressed === undefined ? undefined : pressed}
	class={btn(variant)}
	onclick={onclick}
>
	{@render children()}
</button>
