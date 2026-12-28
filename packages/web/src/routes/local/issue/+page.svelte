<!--
	One issue (`?id=`): the issue, its type and state, what can be done with it, and one timeline, on a computer and on a phone
	(lib/issue-page).
-->
<script lang="ts">
	import Desktop from '#lib/issue-page/Desktop.svelte';
	import Phone from '#lib/issue-page/Phone.svelte';
	import { IssuePage } from '#lib/issue-page/state.svelte.ts';
	import { phoneWindow } from '#lib/phone.svelte.ts';

	const view = new IssuePage();
</script>

{#if phoneWindow()}<Phone {view} />{:else}<Desktop {view} />{/if}
