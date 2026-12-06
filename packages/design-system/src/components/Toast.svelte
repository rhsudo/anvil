<script lang="ts">
	// A short confirmation above the status bar. The caller decides how long it stays; this only renders it.
	import { toast } from '../classes.ts';

	let { message, tone = 'default' }: { message?: string; tone?: 'default' | 'danger' } = $props();
</script>

{#if message}
	<div class="{toast} {tone === 'danger' ? 'text-destructive' : ''}" role="status">
		<span>{message}</span>
	</div>
{/if}
