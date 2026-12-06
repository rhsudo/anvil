<script lang="ts">
	import { progress, progressFill } from '../classes.ts';

	let { value = 0, label }: { value?: number; label?: string } = $props();
	const pct = $derived(Math.max(0, Math.min(100, value)));
</script>

<div class={progress} role="progressbar" aria-valuenow={pct} aria-valuemin="0" aria-valuemax="100" aria-label={label}>
	<i class={progressFill} style:width="{pct}%"></i>
</div>
