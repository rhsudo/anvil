<!-- The files of the repositories on this machine, on a computer and on a phone (lib/files-page). -->
<script lang="ts">
	import Desktop from '#lib/files-page/Desktop.svelte';
	import Phone from '#lib/files-page/Phone.svelte';
	import { FilesPage } from '#lib/files-page/state.svelte.ts';
	import { phoneWindow } from '#lib/phone.svelte.ts';

	const page = new FilesPage();
</script>

{#if phoneWindow()}<Phone {page} />{:else}<Desktop {page} />{/if}
