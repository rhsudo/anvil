<script lang="ts">
	// A pull request's sections: mono labels with counts, a 2px underline for the selected one.
	import { tabItem, tabs } from '../classes.ts';

	export interface PrTab {
		id: string;
		label: string;
		count?: string | number;
	}

	let {
		items,
		value = $bindable('summary'),
		onchange
	}: { items: PrTab[]; value?: string; onchange?: (id: string) => void } = $props();
</script>

<div class={tabs} role="tablist" aria-label="Pull request sections">
	{#each items as item (item.id)}
		<button type="button" class={tabItem} role="tab" aria-selected={value === item.id} onclick={() => ((value = item.id), onchange?.(item.id))}>
			{item.label}
			{#if item.count !== undefined && item.count !== ''}<span class="text-[var(--ds-meta)]">{item.count}</span>{/if}
		</button>
	{/each}
</div>
