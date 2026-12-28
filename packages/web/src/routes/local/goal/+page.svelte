<!-- One goal (goals/group-sessions): the layout the window's size picks, over one state (lib/goal-page). -->
<script lang="ts">
	import Desktop from '#lib/goal-page/Desktop.svelte';
	import Phone from '#lib/goal-page/Phone.svelte';
	import { GoalPage } from '#lib/goal-page/state.svelte.ts';
	import { phoneWindow } from '#lib/phone.svelte.ts';

	const view = new GoalPage();
</script>

{#key view.id}
	{#if phoneWindow()}<Phone {view} />{:else}<Desktop {view} />{/if}
{/key}
