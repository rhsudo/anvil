<script lang="ts">
	// The Anvil mark and name, in the title bar's corner (after the traffic lights in the app).
	import { brand } from '../classes.ts';

	/** Which Anvil this is, when there are several. */
	let { name }: { name?: string } = $props();
</script>

<div class={brand}>
	<svg viewBox="0 0 64 64" class="size-[18px] flex-none text-[var(--ds-mark)]" aria-hidden="true"
		><path fill="currentColor" d="M5 23C9 17 16 14 25 14H59V27H43V31H37V41C37 45 45 45 47 49V56H17V49C19 45 27 45 27 41V31L12 29C8 28 5 26 5 23Z" /></svg
	>
	<b class="font-sans text-[13px] leading-none font-semibold tracking-[-.01em]">Anvil</b>
	{#if name}<span class="min-w-0 truncate font-sans text-[12px] leading-none text-muted-foreground" title={name} data-testid="anvil-name">{name}</span>{/if}
</div>
