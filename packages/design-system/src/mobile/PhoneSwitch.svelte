<script lang="ts">
	// On or off, as a row of a form: a tap anywhere on the row switches it.
	import { field, fieldHelp, fieldLabel, fieldText, toggle } from './classes.ts';

	let {
		checked = $bindable(false),
		label,
		help,
		disabled = false,
		id,
		onchange
	}: {
		checked?: boolean;
		label: string;
		help?: string;
		disabled?: boolean;
		id?: string;
		onchange?: (checked: boolean) => void;
	} = $props();

	const fallbackId = $props.id();
	const inputId = $derived(id ?? fallbackId);
</script>

<label for={inputId} class={field()}>
	<span class={fieldText}>
		<span id="{inputId}-label" class={fieldLabel}>{label}</span>
		{#if help}<span id="{inputId}-help" class={fieldHelp}>{help}</span>{/if}
	</span>
	<input id={inputId} type="checkbox" role="switch" class={toggle} bind:checked {disabled} aria-labelledby="{inputId}-label" aria-describedby={help ? `${inputId}-help` : undefined} onchange={() => onchange?.(checked)} />
</label>
