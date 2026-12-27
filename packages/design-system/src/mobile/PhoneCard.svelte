<script lang="ts">
	// A box for one thing. `ask`: it waits for the reader; its text says what for.
	import type { Snippet } from 'svelte';
	import { card } from './classes.ts';

	let { ask = false, children }: { ask?: boolean; children: Snippet } = $props();
</script>

<div class={card(ask)}>{@render children()}</div>
