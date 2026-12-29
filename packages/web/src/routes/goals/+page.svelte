<!-- Every goal, on a computer and on a phone (lib/goals-page). -->
<script lang="ts">
	import Desktop from '#lib/goals-page/Desktop.svelte';
	import Phone from '#lib/goals-page/Phone.svelte';
	import { GoalsPage } from '#lib/goals-page/state.svelte.ts';
	import { phoneWindow } from '#lib/phone.svelte.ts';

	const goals = new GoalsPage();
</script>

{#if phoneWindow()}<Phone {goals} />{:else}<Desktop {goals} />{/if}
