<script lang="ts">
	// A text field under its words, as a row of a form: one line, or a few with `multiline`.
	import { field, fieldError, fieldHelp, fieldLabel, input, textarea } from './classes.ts';

	let {
		value = $bindable(''),
		label,
		placeholder,
		type = 'text',
		inputmode,
		autocomplete,
		multiline = false,
		help,
		error,
		disabled = false,
		name,
		id,
		onchange
	}: {
		value?: string;
		label: string;
		placeholder?: string;
		type?: 'text' | 'search' | 'url' | 'password' | 'email';
		/** Which keyboard the phone brings: `numeric` for a number. */
		inputmode?: 'text' | 'numeric' | 'decimal' | 'url' | 'email' | 'search';
		autocomplete?: 'off' | 'on' | 'current-password' | 'new-password';
		multiline?: boolean;
		help?: string;
		error?: string;
		disabled?: boolean;
		name?: string;
		id?: string;
		/** The value once committed (Enter, or leaving the field), as a native change event. */
		onchange?: (value: string) => void;
	} = $props();

	const fallbackId = $props.id();
	const inputId = $derived(id ?? fallbackId);
	const words = $derived(error ? `${inputId}-error` : help ? `${inputId}-help` : undefined);
</script>

<div class={field(true)}>
	<div>
		<label for={inputId} class={fieldLabel}>{label}</label>
		{#if help}<p id="{inputId}-help" class={fieldHelp}>{help}</p>{/if}
	</div>
	{#if multiline}
		<textarea id={inputId} {name} class={textarea} bind:value {placeholder} {disabled} aria-invalid={error ? 'true' : undefined} aria-describedby={words} onchange={() => onchange?.(value)}></textarea>
	{:else}
		<input id={inputId} {name} {type} {inputmode} {autocomplete} class={input()} bind:value {placeholder} {disabled} aria-invalid={error ? 'true' : undefined} aria-describedby={words} onchange={() => onchange?.(value)} />
	{/if}
	{#if error}<p id="{inputId}-error" class={fieldError}>{error}</p>{/if}
</div>
