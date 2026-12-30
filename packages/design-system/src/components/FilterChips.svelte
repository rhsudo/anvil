<script lang="ts">
	// The active filters, one chip each, with the clear affordance. Nothing is hidden that the user did not set.
	import { press } from '../press.ts';
	import Icon from './Icon.svelte';
	import type { FilterChipData } from '../types.ts';

	let {
		chips,
		onRemove,
		onClear,
		shown,
		total
	}: {
		chips: FilterChipData[];
		onRemove?: (chip: FilterChipData) => Promise<unknown>;
		onClear?: () => Promise<unknown>;
		shown?: number;
		total?: number;
	} = $props();

	const chip =
		'inline-flex h-5 flex-none items-center gap-1 rounded-[var(--ds-radius)] border border-border bg-card pl-[7px] pr-1 font-mono text-[11px] leading-none text-foreground/85';
</script>

<div class="flex h-[30px] flex-none items-center gap-1.5 overflow-hidden border-b border-[var(--ds-line)] bg-background px-3">
	<span class="font-sans text-[12px] text-muted-foreground">Filtered</span>
	{#each chips as chipData (chipData.key)}
		<span class={chip}>
			<b class="font-normal text-muted-foreground">{chipData.label}</b>
			{chipData.value ?? ''}
			<button
				type="button"
				class="grid h-full place-items-center px-0.5 text-[var(--ds-meta)] hover:text-[var(--ds-danger)]"
				aria-label="Clear {chipData.label}"
				onclick={press(async () => onRemove?.(chipData))}
			>
				<Icon name="close" size={10} />
			</button>
		</span>
	{/each}
	<button type="button" class="px-1.5 font-sans text-[12px] text-muted-foreground hover:text-foreground" onclick={press(async () => onClear?.())}
		>Clear all</button
	>
	{#if shown !== undefined && total !== undefined}
		<span class="font-sans text-[12px] text-muted-foreground">· {shown} of {total}</span>
	{/if}
</div>
