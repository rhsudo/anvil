<script lang="ts">
	// A side panel's section that folds: a quiet caption with a chevron, an optional count and actions at the right.
	// Given an `id`, it remembers whether it was folded (per id, in this browser), so a folded Stats stays folded.
	import type { Snippet } from 'svelte';
	import Icon from './Icon.svelte';

	let {
		title,
		id,
		count,
		sub = false,
		actions,
		children
	}: {
		title: string;
		id?: string;
		count?: number | string;
		/** A section inside a section: its caption sits at the right, as itsaplan's State, People and Planning. */
		sub?: boolean;
		actions?: Snippet;
		children: Snippet;
	} = $props();

	const key = $derived(id ? `anvil.section.${id}` : '');
	let open = $state(true);
	$effect(() => {
		if (key) open = localStorage.getItem(key) !== 'closed';
	});
	function toggle(event: Event) {
		open = (event.currentTarget as HTMLDetailsElement).open;
		if (key) localStorage.setItem(key, open ? 'open' : 'closed');
	}
</script>

<details class="group/s" {open} ontoggle={toggle} aria-label={title}>
	<summary
		class="flex cursor-pointer list-none items-center gap-1.5 py-1 text-[12px] font-medium text-muted-foreground select-none hover:text-foreground [&::-webkit-details-marker]:hidden {sub
			? 'flex-row-reverse border-b border-border pb-1.5'
			: ''}"
	>
		<Icon name={sub ? 'chevron-right' : 'chevron-down'} size={12} class="flex-none transition-transform {sub ? 'group-open/s:rotate-90' : '-rotate-90 group-open/s:rotate-0'}" />
		<span class={sub ? '' : 'flex-1'}>{title}</span>
		{#if count !== undefined && count !== ''}<span class="tabular-nums">{count}</span>{/if}
		{#if sub}<span class="flex-1"></span>{/if}
		{#if actions}<span class="flex items-center gap-1" role="presentation" onclick={(e) => e.preventDefault()}>{@render actions()}</span>{/if}
	</summary>
	<div class="flex flex-col gap-2.5 pt-2.5">{@render children()}</div>
</details>
