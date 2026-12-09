<script lang="ts">
	// Work is happening in the background: a small ring that turns, in the text's colour, with what it waits on for a
	// screen reader.
	import { spinner } from '../classes.ts';

	let { label = 'Working', size = 12 }: { label?: string; size?: number } = $props();
</script>

<span class={spinner} style:width="{size}px" style:height="{size}px" role="status" aria-label={label}></span>
