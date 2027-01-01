<!-- Settings, on a computer and on a phone (lib/settings-page). Every setting saves as it is changed. -->
<script lang="ts">
	import { phoneWindow } from '#lib/phone.svelte.ts';
	import Desktop from '#lib/settings-page/Desktop.svelte';
	import Phone from '#lib/settings-page/Phone.svelte';
	import { SettingsPage } from '#lib/settings-page/state.svelte.ts';

	const page = new SettingsPage();
</script>

{#if phoneWindow()}<Phone {page} />{:else}<Desktop {page} />{/if}
