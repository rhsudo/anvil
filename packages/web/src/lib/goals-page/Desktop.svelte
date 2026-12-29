<!-- The Goals page on a computer: a list (itsaplan's list style). A row opens the goal. The board of issues is Issues. -->
<script lang="ts">
	import { resolve } from '$app/paths';
	import { EmptyState, pill, PRTabs, SearchField, toolbar, toolbarSpacer } from '@anvil/design-system';
	import { GOAL_TONES, goalWords } from '#lib/board.ts';
	import { short } from '#lib/duration.ts';
	import { assistant, mode } from '#lib/mode.svelte.ts';
	import { folderName } from '#lib/terminals.svelte.ts';
	import Title from '#lib/Title.svelte';
	import { Mode } from '../../client/anvil/v1/settings_pb.ts';
	import type { GoalsPage } from './state.svelte.ts';

	let { goals }: { goals: GoalsPage } = $props();
</script>

<Title page="Goals" />

{#if assistant()}
<div class="grid h-full min-h-0 grid-cols-[minmax(0,1fr)] grid-rows-[auto_minmax(0,1fr)]">
	<div class={toolbar}>
		<h1 class="m-0 text-[14px] font-medium">Goals</h1>
		<span class={toolbarSpacer}></span>
		<SearchField label="Search goals" placeholder="Search goals" width="280px" bind:value={goals.query} />
	</div>
	<div class="min-h-0 overflow-y-auto">
		<div class="mx-auto flex max-w-[960px] flex-col gap-4 px-6 py-6">
			<PRTabs label="Goals" bind:value={goals.tab} items={goals.tabs} />
			{#if goals.error}<p role="alert" class="m-0 text-[var(--ds-danger)]">{goals.error}</p>{/if}
			{#if goals.loaded && !goals.shown.length}
				<EmptyState title={goals.empty.title} text={goals.empty.text} />
			{:else}
				<ul class="m-0 flex list-none flex-col pl-0" aria-label="Goals list">
					{#each goals.shown as g (g.id)}
						<li class="border-b border-border last:border-b-0">
							<a class="group/r grid grid-cols-[130px_minmax(0,1fr)_auto] items-center gap-x-4 rounded-[var(--ds-radius)] px-3 py-3 hover:bg-accent" href="{resolve('/local/goal')}?id={encodeURIComponent(g.id)}" data-testid="goal-row">
								<span><span class={pill(GOAL_TONES[g.state])}>{goalWords(g.state)}</span></span>
								<span class="flex min-w-0 flex-col gap-0.5">
									<span class="truncate text-[14px] group-hover/r:underline">{g.title}</span>
									<span class="flex min-w-0 items-center gap-2 text-[12px] text-muted-foreground">
										<span class="flex-none">{folderName(g.cwd)}</span>
										{#if goals.keys[g.issueId]}<span class="flex-none font-mono">{goals.keys[g.issueId]}</span>{/if}
										{#if g.continuedById}<span class="flex-none">continued by a new goal</span>{/if}
									</span>
								</span>
								<span class="text-[12px] whitespace-nowrap text-muted-foreground" title={new Date(Number(g.updatedMs)).toLocaleString()}>{short(goals.now - Number(g.updatedMs))} ago</span>
							</a>
						</li>
					{/each}
				</ul>
			{/if}
		</div>
	</div>
</div>
{:else if mode.known}
	<EmptyState
		title={mode.current === Mode.PAIR ? 'Goals are hidden in Pair mode.' : 'Goals are hidden in Quiet mode.'}
		text="They are kept, and show again in Assistant mode."
	/>
{/if}
