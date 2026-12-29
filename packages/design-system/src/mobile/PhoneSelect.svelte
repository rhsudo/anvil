<script lang="ts">
	// A choice, as a row of a form. A native select on purpose: a tap opens the phone's own picker.
	import { field, fieldError, fieldHelp, fieldLabel, fieldText, select } from './classes.ts';

	let {
		value = $bindable(''),
		label,
		options,
		help,
		error,
		note,
		disabled = false,
		id,
		onchange
	}: {
		value?: string;
		label: string;
		options: { value: string; label: string; disabled?: boolean }[];
		help?: string;
		error?: string;
		/** What its save does now ("Saving…", "Saved"), under the words. */
		note?: string;
		disabled?: boolean;
		id?: string;
		onchange?: (value: string) => void;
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
	<select id={inputId} class={select()} bind:value {disabled} aria-labelledby="{inputId}-label" aria-invalid={error ? 'true' : undefined} aria-describedby={words} onchange={() => onchange?.(value)}>
		{#each options as option (option.value)}
			<option value={option.value} disabled={option.disabled}>{option.label}</option>
		{/each}
	</select>
</label>
