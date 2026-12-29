<script lang="ts">
	// The frame every field shares: its label, the control, then help or an error. Stacked in sheets and short forms;
	// a row in settings, with the label and its help on the left and the control on the right.
	import { fieldError, fieldHelp, fieldLabel, fieldRow, fieldStack } from '../classes.ts';
	import type { Snippet } from 'svelte';

	let {
		id,
		label,
		help,
		error,
		note,
		layout = 'stacked',
		children
	}: {
		/** The control's id: the label points at it. */
		id: string;
		label?: string;
		help?: string;
		error?: string;
		/** What its save does now ("Saving…", "Saved"), under the control. */
		note?: string;
		layout?: 'stacked' | 'row';
		children: Snippet;
	} = $props();
</script>

{#if layout === 'row'}
	<div class={fieldRow}>
		<div class="grid content-start gap-1 pt-[7px]">
			{#if label}<label for={id} class={fieldLabel}>{label}</label>{/if}
			{#if help}<p class={fieldHelp}>{help}</p>{/if}
		</div>
		<div class="grid gap-1.5">
			{@render children()}
			{#if error}<p class={fieldError} role="alert">{error}</p>{:else if note}<p class={fieldHelp}>{note}</p>{/if}
		</div>
	</div>
{:else}
	<div class={fieldStack}>
		{#if label}<label for={id} class={fieldLabel}>{label}</label>{/if}
		{@render children()}
		{#if error}
			<p class={fieldError} role="alert">{error}</p>
		{:else if note || help}
			<p class={fieldHelp}>{note || help}</p>
		{/if}
	</div>
{/if}
