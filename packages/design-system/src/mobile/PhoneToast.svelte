<script lang="ts">
	// A short message under the top bar. The caller decides how long it stays. Its place is always on the page, so a screen
	// reader reads a message when it comes.
	import { toast, toastPlace } from './classes.ts';

	let { message }: { message?: string } = $props();
</script>

<div class="pointer-events-none {toastPlace}" role="status">
	{#if message}<p class={toast}>{message}</p>{/if}
</div>
