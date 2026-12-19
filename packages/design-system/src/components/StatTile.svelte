<script lang="ts">
	// A big number with its label: text only, linking to the page that lists its items when `href` is given.
	import { focusRing, motion } from '../classes.ts';

	let { label, value, detail, href }: { label: string; value: string | number; detail?: string; href?: string } =
		$props();
	const box = `flex min-w-0 flex-col gap-1 rounded-[var(--ds-radius)] border border-border bg-card p-3 text-left`;
</script>

{#snippet body()}
	<span class="truncate text-[12px] text-muted-foreground">{label}</span>
	<span class="text-[28px] leading-none font-semibold text-foreground tabular-nums">{value}</span>
	{#if detail}<span class="truncate text-[12px] text-muted-foreground">{detail}</span>{/if}
{/snippet}

{#if href}
	<a {href} class="{box} {motion} {focusRing} hover:bg-muted">{@render body()}</a>
{:else}
	<div class={box}>{@render body()}</div>
{/if}
