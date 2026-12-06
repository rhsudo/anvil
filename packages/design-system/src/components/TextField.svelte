<script lang="ts">
	import { input } from '../classes.ts';
	import Field from './Field.svelte';

	let {
		value = $bindable(''),
		label,
		placeholder,
		type = 'text',
		help,
		error,
		disabled = false,
		name,
		id,
		layout = 'stacked',
		onchange
	}: {
		value?: string;
		label?: string;
		placeholder?: string;
		type?: 'text' | 'search' | 'url' | 'password' | 'email' | 'number';
		help?: string;
		error?: string;
		disabled?: boolean;
		name?: string;
		id?: string;
		layout?: 'stacked' | 'row';
		/** The value once committed (Enter, or leaving the field), as a native change event. */
		onchange?: (value: string) => void;
	} = $props();

	// Every label needs a target: a caller's id, or one unique to this field (a name is not unique on a page).
	const fallbackId = $props.id();
	const inputId = $derived(id ?? fallbackId);
</script>

<Field id={inputId} {label} {help} {error} {layout}>
	<input id={inputId} {name} {type} class={input} bind:value {placeholder} {disabled} onchange={() => onchange?.(value)} aria-invalid={error ? 'true' : undefined} />
</Field>
