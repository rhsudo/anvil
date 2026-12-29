<!-- The repositories on this machine, on a computer and on a phone (lib/local-page). -->
<script lang="ts">
	import Desktop from '#lib/local-page/Desktop.svelte';
	import Phone from '#lib/local-page/Phone.svelte';
	import { LocalPage } from '#lib/local-page/state.svelte.ts';
	import { phoneWindow } from '#lib/phone.svelte.ts';

	const page = new LocalPage();
</script>

{#if phoneWindow()}<Phone {page} />{:else}<Desktop {page} />{/if}
