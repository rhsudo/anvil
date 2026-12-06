<script lang="ts">
	// A label or system name: sans, small, hairline border. The optional dot names its colour.
	import { tag } from '../classes.ts';
	import type { Snippet } from 'svelte';

	let { dot, children }: { dot?: string; children: Snippet } = $props();
</script>

<span class={tag}>
	{#if dot}<i class="block size-[7px] rounded-[2px]" style:background={dot}></i>{/if}
	{@render children()}
</span>
