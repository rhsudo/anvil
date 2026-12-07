<!-- Every goal across repositories (goals/group-sessions), newest first. A goal starts from a saved issue's page. -->
<script lang="ts">
	import { onMount } from 'svelte';
	import { ConnectError } from '@connectrpc/connect';
	import { Banner, EmptyState, Toolbar } from '@anvil/design-system';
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

<div class="grid h-full min-h-0 grid-cols-[minmax(0,1fr)] grid-rows-[auto_auto_minmax(0,1fr)]">
	<Toolbar title="Goals" sub="issue → goal → groups → pull requests" />
	<div>{#if error}<Banner tone="danger" icon="alert">{error}</Banner>{/if}</div>
	<div class="min-h-0 overflow-y-auto">
		{#if loaded && !goals.length}
			<EmptyState title="None yet" text="Set one up from a saved issue's page (Local › Issues)." />
		{:else}
			<div class="px-4 py-3"><GoalList {goals} label="Goals" repo /></div>
		{/if}
	</div>
</div>
