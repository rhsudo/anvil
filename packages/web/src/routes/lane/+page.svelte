<!-- One lane (`?id=`), reached from its row on the Issues page, on a computer and on a phone (lib/lane-page). -->
<script lang="ts">
	import Desktop from '#lib/lane-page/Desktop.svelte';
	import Phone from '#lib/lane-page/Phone.svelte';
	import { LanePage } from '#lib/lane-page/state.svelte.ts';
	import { phoneWindow } from '#lib/phone.svelte.ts';

	const view = new LanePage();
</script>

{#if phoneWindow()}<Phone {view} />{:else}<Desktop {view} />{/if}
