<script lang="ts">
	// A pull request's sections: mono labels with counts, a 2px underline for the selected one. Given links, it is a
	// nav of links with the current one marked; otherwise a tablist.
	import { tabItem, tabs } from '../classes.ts';
	import type { PrTab } from '../types.ts';

	let {
		items,
		value = $bindable('summary'),
		label = 'Pull request sections',
		onchange
	}: { items: PrTab[]; value?: string; label?: string; onchange?: (id: string) => void } = $props();
</script>

{#snippet count(item: PrTab)}
	{#if item.count !== undefined && item.count !== ''}<span class="text-[var(--ds-meta)]">{item.count}</span>{/if}
{/snippet}

{#if items.every((item) => item.href)}
	<nav class={tabs} aria-label={label}>
		{#each items as item (item.id)}
			<a class={tabItem} href={item.href} aria-current={value === item.id ? 'page' : undefined}>{item.label} {@render count(item)}</a>
		{/each}
	</nav>
{:else}
	<div class={tabs} role="tablist" aria-label={label}>
		{#each items as item (item.id)}
			<button type="button" class={tabItem} role="tab" aria-selected={value === item.id} onclick={() => ((value = item.id), onchange?.(item.id))}>
				{item.label}
				{@render count(item)}
			</button>
		{/each}
	</div>
{/if}
