<script lang="ts">
	// On or off, as a row of a form: a tap anywhere on the row switches it.
	import { field, fieldError, fieldHelp, fieldLabel, fieldText, toggle } from './classes.ts';

	let {
		checked = $bindable(false),
		label,
		help,
		error,
		note,
		disabled = false,
		id,
		onchange
	}: {
		checked?: boolean;
		label: string;
		help?: string;
		error?: string;
		/** What its save does now ("Saving…", "Saved"), under the words. */
		note?: string;
		disabled?: boolean;
		id?: string;
		onchange?: (checked: boolean) => void;
	} = $props();

	const fallbackId = $props.id();
	const inputId = $derived(id ?? fallbackId);
	const words = $derived([help && `${inputId}-help`, (error || note) && `${inputId}-said`].filter(Boolean).join(' ') || undefined);
</script>

<label for={inputId} class={field()}>
	<span class={fieldText}>
		<span id="{inputId}-label" class={fieldLabel}>{label}</span>
		{#if help}<span id="{inputId}-help" class={fieldHelp}>{help}</span>{/if}
		{#if error}<span id="{inputId}-said" class={fieldError} role="alert">{error}</span>{:else if note}<span id="{inputId}-said" class={fieldHelp}>{note}</span>{/if}
	</span>
	<input id={inputId} type="checkbox" role="switch" class={toggle} bind:checked {disabled} aria-labelledby="{inputId}-label" aria-invalid={error ? 'true' : undefined} aria-describedby={words} onchange={() => onchange?.(checked)} />
</label>
