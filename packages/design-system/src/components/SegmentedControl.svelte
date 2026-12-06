<script lang="ts">
	// Saved views, lanes, layouts: one choice at a time, in a 22px track.
	import { seg, segItem } from '../classes.ts';

	export interface SegmentItem {
		id: string;
		label: string;
		count?: number | string;
		title?: string;
		disabled?: boolean;
	}

	let {
		items,
		value = $bindable(''),
		label,
		onchange
	}: {
		items: SegmentItem[];
		value?: string;
		label: string;
		onchange?: (id: string) => void;
	} = $props();

	function choose(id: string) {
		value = id;
		onchange?.(id);
	}
</script>

<div class={seg} role="group" aria-label={label}>
	{#each items as item (item.id)}
		<button
			type="button"
			class={segItem}
			aria-pressed={value === item.id}
			title={item.title}
			disabled={item.disabled}
			onclick={() => choose(item.id)}
		>
			{item.label}
			{#if item.count !== undefined}<span class="ml-1 font-mono text-[var(--ds-meta)]">{item.count}</span>{/if}
		</button>
	{/each}
</div>
