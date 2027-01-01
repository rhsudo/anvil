<!--
	A generic conversation: oldest-first turns rendered by `render`, an optional empty snippet, and a bottom input.
	The caller owns the turn model and sending; this component only handles the draft, Enter submission and the guard.
	A new turn scrolls to its top, and again once its answer gives it the room, so a long one reads from its start; nothing
	follows it to the end.
-->
<script lang="ts" generics="T">
	import { Button, input } from '@anvil/design-system';
	import { tick, type Snippet } from 'svelte';

	let {
		turns,
		render,
		empty,
		label = 'Conversation',
		inputLabel = 'Message',
		placeholder = 'Type a message',
		submitLabel = 'Send',
		loading = false,
		draft = $bindable(''),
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
		/** What is typed and not sent yet. */
		draft?: string;
		onsubmit: (text: string) => void | Promise<void>;
	} = $props();

	let box: HTMLDivElement | undefined = $state();
	let shown = 0;
	let waited = false;

	$effect(() => {
		const n = turns.length;
		const grew = n > shown;
		const answered = waited && !loading;
		shown = n;
		waited = loading;
		if (grew || answered) void tick().then(() => toTop(box?.querySelector('ol > li:last-child')));
	});

	/** Scrolls only this box (never the page) so the turn's top sits at the box's top. */
	function toTop(turn: Element | null | undefined) {
		if (!box || !turn) return;
		box.scrollTop += turn.getBoundingClientRect().top - box.getBoundingClientRect().top;
	}

	function submit() {
		const text = draft.trim();
		if (!text || loading) return;
		draft = '';
		void onsubmit(text);
	}
</script>

<div class="flex min-h-0 flex-1 flex-col gap-3">
	<div class="min-h-0 flex-1 overflow-auto" bind:this={box}>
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
