<script lang="ts">
	import { textarea } from '../classes.ts';
	import Field from './Field.svelte';

	let {
		value = $bindable(''),
		label,
		placeholder,
		rows = 3,
		help,
		error,
		note,
		disabled = false,
		name,
		id,
		layout = 'stacked',
		form,
		onchange
	}: {
		value?: string;
		label?: string;
		placeholder?: string;
		rows?: number;
		help?: string;
		error?: string;
		/** What its save does now ("Saving…", "Saved"), under the control. */
		note?: string;
		disabled?: boolean;
		name?: string;
		id?: string;
		layout?: 'stacked' | 'row';
		/** The id of a form elsewhere on the page that this field belongs to. */
		form?: string;
		/** The value once the reader leaves the field, as a native change event. */
		onchange?: (value: string) => void;
	} = $props();

	// Every label needs a target: a caller's id, or one unique to this field (a name is not unique on a page).
	const fallbackId = $props.id();
	const inputId = $derived(id ?? fallbackId);
</script>

<Field id={inputId} {label} {help} {error} {note} {layout}>
	<textarea id={inputId} {name} {form} class={textarea} bind:value {placeholder} {rows} {disabled} onchange={() => onchange?.(value)} aria-invalid={error ? 'true' : undefined}></textarea>
</Field>
