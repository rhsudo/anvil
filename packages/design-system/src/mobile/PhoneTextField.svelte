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
		literal = false,
		suggestions,
		help,
		error,
		note,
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
		/** What its save does now ("Saving…", "Saved"), under the field. */
		note?: string;
		/** Taken as typed: the keyboard corrects and capitalises nothing (a command, an address, a name). */
		literal?: boolean;
		/** What the keyboard offers to fill in; anything else may be typed. One line only. */
		suggestions?: string[];
		disabled?: boolean;
		name?: string;
		id?: string;
		/** The value once committed (Enter, or leaving the field), as a native change event. */
		onchange?: (value: string) => void;
	} = $props();

	const fallbackId = $props.id();
	const inputId = $derived(id ?? fallbackId);
	const words = $derived([help && `${inputId}-help`, (error || note) && `${inputId}-said`].filter(Boolean).join(' ') || undefined);
	const typing = $derived(literal ? ({ autocapitalize: 'off', autocorrect: 'off', spellcheck: false } as const) : {});
</script>

<div class={field(true)}>
	<div>
		<label for={inputId} class={fieldLabel}>{label}</label>
		{#if help}<p id="{inputId}-help" class={fieldHelp}>{help}</p>{/if}
	</div>
	{#if multiline}
		<textarea id={inputId} {name} {...typing} class={textarea} bind:value {placeholder} {disabled} aria-invalid={error ? 'true' : undefined} aria-describedby={words} onchange={() => onchange?.(value)}></textarea>
	{:else}
		<input id={inputId} {name} {...typing} {type} {inputmode} {autocomplete} list={suggestions && `${inputId}-list`} class={input()} bind:value {placeholder} {disabled} aria-invalid={error ? 'true' : undefined} aria-describedby={words} onchange={() => onchange?.(value)} />
		{#if suggestions}<datalist id="{inputId}-list">{#each suggestions as s (s)}<option value={s}></option>{/each}</datalist>{/if}
	{/if}
	{#if error}<p id="{inputId}-said" class={fieldError} role="alert">{error}</p>{:else if note}<p id="{inputId}-said" class={fieldHelp}>{note}</p>{/if}
</div>
