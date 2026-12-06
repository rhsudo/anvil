<script lang="ts">
	// Go to a PR, a screen, or an action: one input, grouped results, arrow keys, Enter. The caller supplies the
	// results and receives the choice.
	import { sheet } from '../classes.ts';
	import Icon from './Icon.svelte';
	import type { PaletteResultData } from '../types.ts';

	let {
		open = $bindable(false),
		results,
		onSelect
	}: {
		open?: boolean;
		results: PaletteResultData[];
		onSelect?: (result: PaletteResultData) => void;
	} = $props();

	let dialog = $state<HTMLDialogElement>();
	let query = $state('');
	let active = $state(0);

	const shown = $derived(
		results.filter((result) => {
			const q = query.trim().toLowerCase();
			return !q || result.label.toLowerCase().includes(q) || result.group.toLowerCase().includes(q);
		})
	);

	$effect(() => {
		if (!dialog) return;
		if (open && !dialog.open) {
			query = '';
			active = 0;
			dialog.showModal();
		} else if (!open && dialog.open) dialog.close();
	});

	function choose(result: PaletteResultData) {
		open = false;
		onSelect?.(result);
	}

	function keydown(event: KeyboardEvent) {
		if (event.key === 'ArrowDown') {
			event.preventDefault();
			active = Math.min(active + 1, shown.length - 1);
		} else if (event.key === 'ArrowUp') {
			event.preventDefault();
			active = Math.max(active - 1, 0);
		} else if (event.key === 'Enter' && shown[active]) {
			event.preventDefault();
			choose(shown[active]);
		}
	}
</script>

<dialog
	bind:this={dialog}
	class="{sheet} mt-[12vh] w-[min(620px,calc(100vw-32px))]"
	aria-label="Command palette"
	onclose={() => (open = false)}
>
	<div class="border-b border-border">
		<input
			class="w-full border-0 bg-transparent px-3.5 py-3 font-sans text-[15px] leading-none text-foreground placeholder:text-muted-foreground focus:outline-none"
			type="text"
			placeholder="Go to a PR, screen, or action…"
			autocomplete="off"
			spellcheck="false"
			aria-label="Command palette search"
			bind:value={query}
			oninput={() => (active = 0)}
			onkeydown={keydown}
		/>
	</div>
	<div class="max-h-[46vh] overflow-y-auto p-1.5" role="listbox" aria-label="Results">
		{#each shown as result, index (result.id)}
			{#if index === 0 || shown[index - 1].group !== result.group}
				<div class="px-2 pb-1 pt-2 font-mono text-[10px] font-medium uppercase leading-none tracking-[.07em] text-[var(--ds-meta)]">{result.group}</div>
			{/if}
			<button
				type="button"
				class="flex w-full items-center gap-2.5 rounded-[var(--ds-radius)] border-0 bg-transparent px-2 py-1.5 text-left font-sans text-[13px] text-foreground/85 aria-selected:bg-accent aria-selected:text-foreground hover:bg-accent hover:text-foreground"
				role="option"
				aria-selected={index === active}
				onclick={() => choose(result)}
			>
				{#if result.icon}<Icon name={result.icon} size={14} class="text-muted-foreground" />{/if}
				<span class="min-w-0 truncate">{result.label}</span>
				<span class="ml-auto font-mono text-[10px] uppercase tracking-[.06em] text-[var(--ds-meta)]">{result.group}</span>
			</button>
		{:else}
			<div class="px-3 py-6 text-center font-sans text-[13px] text-muted-foreground">Nothing matches.</div>
		{/each}
	</div>
</dialog>
