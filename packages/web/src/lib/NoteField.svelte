<!--
	A note or a comment, one way everywhere: static text until you choose Edit, then a Monaco editor with Save and Cancel
	(⌘↩ / Esc). Saving or cancelling makes it static again. Empty, it is a "+ label" button that opens the editor.
-->
<script lang="ts">
	import { btn } from '@anvil/design-system';
	import Editor from './Editor.svelte';

	let {
		value = $bindable(''),
		label,
		placeholder = '',
		height = 120,
		start = false,
		onremove,
		ondone
	}: {
		value?: string;
		label: string;
		placeholder?: string;
		height?: number;
		/** Open in the editor at once (a comment just begun). */
		start?: boolean;
		/** Delete, beside Edit (a comment that goes with its text); without it, Remove clears the text. */
		onremove?: () => void;
		/** After Save or Cancel: the owner can fold the field away. */
		ondone?: () => void;
	} = $props();

	// The edit is a copy: only Save changes the value.
	let draft = $state<string | null>(null);
	let begun = false;
	$effect.pre(() => {
		// Each time `start` turns on, once: the owner turns it off on Save or Cancel (`ondone`).
		if (!start) begun = false;
		else if (!begun) {
			begun = true;
			draft = value;
		}
	});
	function save() {
		const text = draft ?? value;
		value = text.trim() ? text : '';
		draft = null;
		ondone?.();
	}
	function cancel() {
		draft = null;
		ondone?.();
	}
</script>

{#if draft !== null}
	<div class="flex flex-col gap-1.5" role="group" aria-label={label}>
		<Editor bind:value={draft} {label} {placeholder} {height} onsave={save} oncancel={cancel} />
		<div class="flex gap-1">
			<button type="button" class={btn()} onclick={save}>Save</button>
			<button type="button" class={btn('ghost')} onclick={cancel}>Cancel</button>
		</div>
	</div>
{:else if value.trim()}
	<div class="flex flex-col gap-1" role="group" aria-label={label}>
		<p class="m-0 text-[length:var(--type-control)] leading-snug whitespace-pre-wrap">{value}</p>
		<div class="flex gap-1">
			<button type="button" class={btn('ghost')} onclick={() => (draft = value)}>Edit</button>
			<button type="button" class={btn('ghost')} onclick={() => (onremove ? onremove() : (value = ''))}>{onremove ? 'Delete' : 'Remove'}</button>
		</div>
	</div>
{:else if onremove}
	<!-- A comment saved without words still marks its text: it can be written or deleted. -->
	<div class="flex gap-1" role="group" aria-label={label}>
		<button type="button" class={btn('ghost')} onclick={() => (draft = '')}>+ {label}</button>
		<button type="button" class={btn('ghost')} onclick={onremove}>Delete</button>
	</div>
{:else}
	<button type="button" class="{btn('ghost')} self-start" onclick={() => (draft = '')}>+ {label}</button>
{/if}
