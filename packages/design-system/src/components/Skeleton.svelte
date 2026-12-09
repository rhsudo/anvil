<script lang="ts">
	// A placeholder in the shape of what is loading: one bar per line, so the page keeps its layout until it arrives.
	import { skeleton } from '../classes.ts';

	let { lines = 1, class: className = '' }: { lines?: number; class?: string } = $props();
	// Ragged widths read as text, not as a table.
	const WIDTHS = ['92%', '76%', '84%', '58%', '70%', '88%'];
</script>

<div class="flex flex-col gap-2 {className}" aria-hidden="true">
	{#each { length: lines }, i (i)}<i class={skeleton} style:width={WIDTHS[i % WIDTHS.length]}></i>{/each}
</div>
