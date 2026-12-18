<script lang="ts">
	// A checkbox anywhere in the app ("Viewed", a step, a checklist item, "Mark reviewed"), drawn as the same switch as
	// CheckboxField so every checkbox looks alike; CheckboxField adds a field's label and help. A real checkbox, so
	// Space, forms and screen readers work; `children` is its label, and any other attribute (aria-label, data-testid,
	// aria-busy) goes on the box.
	import type { Snippet } from 'svelte';
	import type { HTMLInputAttributes } from 'svelte/elements';
	import { toggle } from '../classes.ts';

	let {
		checked = $bindable(false),
		disabled = false,
		onchange,
		class: labelClass = '',
		full = false,
		children,
		...rest
	}: Omit<HTMLInputAttributes, 'type' | 'checked' | 'onchange' | 'class'> & {
		checked?: boolean;
		disabled?: boolean;
		onchange?: (checked: boolean) => void;
		/** The label's classes: its text size and spacing. */
		class?: string;
		/** Spread over the row, the switch at its right edge: in a list, so the switches line up. */
		full?: boolean;
		children?: Snippet;
	} = $props();
</script>

<!-- The label first, the switch after it (the reader, 2026-12-18): every switch in the app sits right of its words. -->
<label class="{full ? 'flex w-full justify-between' : 'inline-flex'} items-center gap-2 {disabled ? '' : 'cursor-pointer'} {labelClass}">
	{#if children}<span class="flex min-w-0 items-center gap-2">{@render children()}</span>{/if}
	<input type="checkbox" class={toggle} {disabled} bind:checked onchange={() => onchange?.(checked)} {...rest} />
</label>
