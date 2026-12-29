<script lang="ts">
	// An on/off setting drawn as a switch: still a real checkbox (role="switch"), so Space, forms and screen readers
	// work as they should. Its label always comes first, the switch after it: stacked, beside the label; as a row, at the row's right edge.
	import { fieldError, fieldHelp, fieldLabel, fieldRow, toggle } from '../classes.ts';

	let {
		checked = $bindable(false),
		label,
		help,
		error,
		note,
		disabled = false,
		name,
		id,
		layout = 'stacked',
		onchange
	}: {
		checked?: boolean;
		label: string;
		help?: string;
		error?: string;
		/** What its save does now ("Saving…", "Saved"), under the label. */
		note?: string;
		disabled?: boolean;
		name?: string;
		id?: string;
		layout?: 'stacked' | 'row';
		onchange?: (checked: boolean) => void;
	} = $props();

	const fallbackId = $props.id();
	const inputId = $derived(id ?? fallbackId);
</script>

{#snippet said()}
	{#if error}<p class={fieldError} role="alert">{error}</p>{:else if note}<p class={fieldHelp}>{note}</p>{/if}
{/snippet}

{#if layout === 'row'}
	<div class={fieldRow}>
		<div class="grid content-start gap-1">
			<label for={inputId} class={fieldLabel}>{label}</label>
			{#if help}<p class={fieldHelp}>{help}</p>{/if}
			{@render said()}
		</div>
		<span class="justify-self-end">
			<input id={inputId} type="checkbox" role="switch" {name} {disabled} bind:checked class={toggle} onchange={() => onchange?.(checked)} />
		</span>
	</div>
{:else}
	<div class="grid gap-1 py-1">
		<span class="flex items-center gap-2.5">
			<label for={inputId} class="{fieldLabel} {disabled ? 'opacity-50' : 'cursor-pointer'}">{label}</label>
			<input id={inputId} type="checkbox" role="switch" {name} {disabled} bind:checked class={toggle} onchange={() => onchange?.(checked)} />
		</span>
		{#if help}<p class={fieldHelp}>{help}</p>{/if}
		{@render said()}
	</div>
{/if}
