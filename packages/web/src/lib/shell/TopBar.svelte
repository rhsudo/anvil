<!-- What a page adds to the phone's top bar, beside its title (Title.svelte): a second line, its own buttons, and where Back leads
     when that isn't the page before.
     The frame draws the buttons, so they outlive an `{#if}` around this for a moment: they check again what they read. -->
<script lang="ts">
	import type { Snippet } from 'svelte';
	import { topBar } from './topBar.svelte.ts';

	let { sub, back, children }: { sub?: string; back?: string; children?: Snippet } = $props();

	// Not `$effect.pre`: it would run before the page left cleans up, and be cleared by it.
	$effect(() => {
		const mine = (topBar.now = { sub, back, actions: children });
		// The next page's may already be there.
		return () => {
			if (topBar.now === mine) topBar.now = {};
		};
	});
</script>
