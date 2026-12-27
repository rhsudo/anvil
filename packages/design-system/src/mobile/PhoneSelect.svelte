<script lang="ts">
	// A choice, as a row of a form. A native select on purpose: a tap opens the phone's own picker.
	import { field, fieldHelp, fieldLabel, fieldText, select } from './classes.ts';

	let {
		value = $bindable(''),
		label,
		options,
		help,
		disabled = false,
		id,
		onchange
	}: {
		value?: string;
		label: string;
		options: { value: string; label: string; disabled?: boolean }[];
		help?: string;
		disabled?: boolean;
		id?: string;
		onchange?: (value: string) => void;
	} = $props();

	const fallbackId = $props.id();
	const inputId = $derived(id ?? fallbackId);
</script>

<label for={inputId} class={field()}>
	<span class={fieldText}>
		<span id="{inputId}-label" class={fieldLabel}>{label}</span>
		{#if help}<span id="{inputId}-help" class={fieldHelp}>{help}</span>{/if}
	</span>
	<select id={inputId} class={select()} bind:value {disabled} aria-labelledby="{inputId}-label" aria-describedby={help ? `${inputId}-help` : undefined} onchange={() => onchange?.(value)}>
		{#each options as option (option.value)}
			<option value={option.value} disabled={option.disabled}>{option.label}</option>
		{/each}
	</select>
</label>
