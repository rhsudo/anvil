<script lang="ts">
	// The Anvil mark and name, in the title bar's corner where the window has no traffic lights (a browser tab).
	import { brand } from '../classes.ts';

	let { compact = false }: { /** The mark alone, beside a collapsed rail. */ compact?: boolean } = $props();
</script>

<div class={brand} class:justify-center={compact}>
	<svg viewBox="0 0 64 64" class="size-[18px] flex-none text-[var(--ds-brand)]" aria-hidden="true"
		><path fill="currentColor" d="M5 23C9 17 16 14 25 14H59V27H43V31H37V41C37 45 45 45 47 49V56H17V49C19 45 27 45 27 41V31L12 29C8 28 5 26 5 23Z" /></svg
	>
	{#if compact}<span class="sr-only">Anvil</span>{:else}<b class="font-sans text-[13px] leading-none font-semibold tracking-[-.01em]">Anvil</b>{/if}
</div>
