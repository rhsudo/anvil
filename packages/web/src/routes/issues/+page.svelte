<!-- The Issues page: the list by lane and the board, on a computer and on a phone (lib/issues-page). -->
<script lang="ts">
	import Desktop from '#lib/issues-page/Desktop.svelte';
	import Phone from '#lib/issues-page/Phone.svelte';
	import { IssuesPage } from '#lib/issues-page/state.svelte.ts';
	import { phoneWindow } from '#lib/phone.svelte.ts';

	const issues = new IssuesPage();
</script>

{#if phoneWindow()}<Phone {issues} />{:else}<Desktop {issues} />{/if}
