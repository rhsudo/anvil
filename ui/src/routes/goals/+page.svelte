<!-- Every goal across repositories (goals/group-sessions), newest first. A goal starts from a saved issue's page. -->
<script lang="ts">
	import { onMount } from 'svelte';
	import { ConnectError } from '@connectrpc/connect';
	import { goal } from '#lib/api.ts';
	import GoalList from '#lib/GoalList.svelte';
	import type { Goal } from '../../client/anvil/v1/goal_pb.ts';

	let goals = $state<Goal[]>([]);
	let loaded = $state(false);
	let error = $state('');
	onMount(() => {
		goal.listGoals({}).then(
			(r) => ((goals = r.goals), (loaded = true)),
			(e) => (error = ConnectError.from(e).rawMessage)
		);
	});
</script>

<svelte:head><title>Goals · Anvil</title></svelte:head>

<div class="flex flex-col gap-3 pb-8">
	<h1 class="text-xl font-semibold tracking-tight">Goals</h1>
	{#if error}<p role="alert" class="text-destructive">{error}</p>{/if}
	{#if loaded && !goals.length}
		<p class="text-[length:var(--type-control)] text-muted-foreground">None yet. Set one up from a saved issue's page (Local › Issues).</p>
	{/if}
	<GoalList {goals} label="Goals" repo />
</div>
