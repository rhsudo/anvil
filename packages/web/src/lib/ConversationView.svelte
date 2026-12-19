<!--
	A generic conversation: oldest-first turns rendered by `render`, an optional empty snippet, and a bottom input.
	The caller owns the turn model and sending; this component only handles the draft, Enter submission and the guard.
-->
<script lang="ts" generics="T">
	import { Button, input } from '@anvil/design-system';
	import { tail } from './tail.ts';
	import type { Snippet } from 'svelte';

	let {
		turns,
		render,
		empty,
		label = 'Conversation',
		inputLabel = 'Message',
		placeholder = 'Type a message',
		submitLabel = 'Send',
		loading = false,
		onsubmit
	}: {
		turns: T[];
		render: Snippet<[T]>;
		empty?: Snippet;
		label?: string;
		inputLabel?: string;
		placeholder?: string;
		submitLabel?: string;
		loading?: boolean;
		onsubmit: (text: string) => void | Promise<void>;
	} = $props();

	let draft = $state('');

	function submit() {
		const text = draft.trim();
		if (!text || loading) return;
		draft = '';
		void onsubmit(text);
	}
</script>

<div class="flex min-h-0 flex-1 flex-col gap-3">
	<div class="min-h-0 flex-1 overflow-auto" use:tail>
		{#if !turns.length}
			{#if empty}{@render empty()}{/if}
		{:else}
			<ol class="space-y-5" aria-label={label}>
				{#each turns as turn, i (i)}
					<li class="flex flex-col gap-2" data-testid="turn">{@render render(turn)}</li>
				{/each}
			</ol>
		{/if}
	</div>
	<form
		class="flex flex-none items-center gap-2"
		onsubmit={(e) => {
			e.preventDefault();
			submit();
		}}
	>
		<input class="{input} flex-1" type="text" aria-label={inputLabel} {placeholder} bind:value={draft} />
		<Button type="submit" variant="primary" disabled={!draft.trim() || loading}>{submitLabel}</Button>
	</form>
</div>
