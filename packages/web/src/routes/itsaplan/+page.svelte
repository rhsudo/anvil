<!--
	itsaplan's projects (goal "itsaplan integration"): every project the reader's API key can see. A project opens its
	board, initiatives, cycles and docs.
-->
<script lang="ts">
	import { onMount } from 'svelte';
	import { resolve } from '$app/paths';
	import { Banner, EmptyState, Toolbar } from '@anvil/design-system';
	import { itsaplan as api } from '#lib/api.ts';
	import { reason } from '#lib/itsaplan.svelte.ts';
	import type { ItsaplanProject } from '../../client/anvil/v1/itsaplan_pb.ts';

	let projects = $state<ItsaplanProject[]>([]);
	let loaded = $state(false);
	let error = $state('');
	onMount(() => {
		api.listProjects({}).then(
			(r) => {
				projects = r.projects;
				loaded = true;
			},
			(e) => (error = reason(e))
		);
	});
</script>

<svelte:head><title>itsaplan · Anvil</title></svelte:head>

<div class="grid h-full min-h-0 grid-cols-[minmax(0,1fr)] grid-rows-[auto_minmax(0,1fr)]">
	<Toolbar title="itsaplan" sub="{projects.length} {projects.length === 1 ? 'project' : 'projects'}" />
	<div class="min-h-0 overflow-y-auto">
		{#if error}<Banner tone="danger" icon="alert">{error}</Banner>{/if}
		{#if loaded && !projects.length}
			<EmptyState title="No projects" text="This API key can't see any itsaplan project." />
		{/if}
		<ul class="m-0 list-none p-0" aria-label="Projects">
			{#each projects as p (p.id)}
				<li>
					<a class="flex h-[var(--ds-row-h)] items-center gap-3 border-b border-[var(--ds-line)] px-3 hover:bg-muted" href="{resolve('/itsaplan/project')}?key={encodeURIComponent(p.ref)}">
						<span class="font-mono text-[12px] text-muted-foreground">{p.key}</span>
						<span class="font-sans text-[13px] text-foreground">{p.name}</span>
					</a>
				</li>
			{/each}
		</ul>
	</div>
</div>
