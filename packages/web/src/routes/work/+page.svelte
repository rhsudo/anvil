<!-- The work queue, on a computer and on a phone (lib/work-page). -->
<script lang="ts">
	import Desktop from '#lib/work-page/Desktop.svelte';
	import Phone from '#lib/work-page/Phone.svelte';
	import { WorkPage } from '#lib/work-page/state.svelte.ts';
	import { phoneWindow } from '#lib/phone.svelte.ts';

	const view = new WorkPage();
</script>

{#if phoneWindow()}<Phone {view} />{:else}<Desktop {view} />{/if}
