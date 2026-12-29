<!-- Everything worth seeing in Anvil, on a computer and on a phone (lib/overview-page). -->
<script lang="ts">
	import Desktop from '#lib/overview-page/Desktop.svelte';
	import Phone from '#lib/overview-page/Phone.svelte';
	import { OverviewPage } from '#lib/overview-page/state.svelte.ts';
	import { phoneWindow } from '#lib/phone.svelte.ts';

	const page = new OverviewPage();
</script>

{#if phoneWindow()}<Phone {page} />{:else}<Desktop {page} />{/if}
