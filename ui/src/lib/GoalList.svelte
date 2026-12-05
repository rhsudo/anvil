<!--
	Goals (goals/group-sessions), newest first: title, state and date, each linking to its page. Local lists a
	repository's; the Goals page lists every one with its repository.
-->
<script lang="ts">
	import { resolve } from '$app/paths';
	import { folderName } from './terminals.svelte.ts';
	import type { Goal } from '../client/anvil/v1/goal_pb.ts';

	let { goals, label, repo = false }: { goals: Goal[]; label: string; repo?: boolean } = $props();
</script>

<ul aria-label={label}>
	{#each goals as g (g.id)}
		<li class="flex items-baseline gap-3 rounded-md px-2 py-1.5 hover:bg-accent" data-testid="goal">
			<a class="font-medium hover:underline" href="{resolve('/local/goal')}?id={encodeURIComponent(g.id)}">{g.title}</a>
			{#if repo}<span class="text-[length:var(--type-caption)] text-muted-foreground">{folderName(g.cwd)}</span>{/if}
			<span class="text-[length:var(--type-caption)] text-muted-foreground" data-testid="goal-progress">{g.progress.replaceAll('_', ' ')}</span>
			<span class="ml-auto text-[length:var(--type-caption)] text-muted-foreground">{new Date(Number(g.createdMs)).toLocaleDateString()}</span>
		</li>
	{/each}
</ul>
