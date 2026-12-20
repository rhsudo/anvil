<!--
	Every goal, as a list (itsaplan's list style): Active (setting up or ready), Finished (done or ended) and Cancelled
	(its setup cancelled), each with its count, a search over titles and issue keys, newest first. A row opens the goal.
	The board of issues is Issues.
-->
<script lang="ts">
	import { resolve } from '$app/paths';
	import { ConnectError } from '@connectrpc/connect';
	import { EmptyState, pill, PRTabs, SearchField, toolbar, toolbarSpacer, type Tone } from '@anvil/design-system';
	import { goal as goals, issue as issues } from '#lib/api.ts';
	import { short } from '#lib/duration.ts';
	import { assistant, mode } from '#lib/mode.svelte.ts';
	import { Mode } from '../../client/anvil/v1/settings_pb.ts';
	import type { Goal } from '../../client/anvil/v1/goal_pb.ts';

	let list = $state<Goal[]>([]);
	/** Each issue's Anvil key, by id. */
	let keys = $state<Record<string, string>>({});
	let loaded = $state(false);
	let error = $state('');
	let query = $state('');
	let tab = $state('active');

	$effect(() => {
		Promise.all([goals.listGoals({}), issues.listIssues({})])
			.then(([g, i]) => {
				list = g.goals;
				keys = Object.fromEntries(i.issues.map((x) => [x.id, x.key]));
				loaded = true;
			})
			.catch((e: unknown) => (error = ConnectError.from(e).rawMessage));
	});

	const TABS: Record<string, string[]> = { active: ['setup', 'facts_accepted', 'ready'], finished: ['done', 'ended'], cancelled: ['setup_cancelled'] };
	const TONES: Record<string, Tone> = { setup: 'info', facts_accepted: 'info', setup_cancelled: 'warn', ready: 'ok', ended: 'muted', done: 'merged' };
	const now = Date.now();
	const matches = (g: Goal) => {
		const q = query.trim().toLowerCase();
		return !q || [g.title, g.issueTitle, keys[g.issueId] ?? ''].some((t) => t.toLowerCase().includes(q));
	};
	const inTab = (t: string) => list.filter((g) => TABS[t].includes(g.progress) && matches(g)).sort((a, b) => Number(b.updatedMs - a.updatedMs));
	const shown = $derived(inTab(tab));
	const tabs = $derived([
		{ id: 'active', label: 'Active', count: inTab('active').length },
		{ id: 'finished', label: 'Finished', count: inTab('finished').length },
		{ id: 'cancelled', label: 'Cancelled', count: inTab('cancelled').length }
	]);
	const repo = (cwd: string) => cwd.split('/').filter(Boolean).at(-1) ?? cwd;
</script>

<svelte:head><title>Goals · Anvil</title></svelte:head>

{#if assistant()}
<div class="grid h-full min-h-0 grid-cols-[minmax(0,1fr)] grid-rows-[auto_minmax(0,1fr)]">
	<div class={toolbar}>
		<h1 class="m-0 text-[14px] font-medium">Goals</h1>
		<span class={toolbarSpacer}></span>
		<SearchField label="Search goals" placeholder="Search goals" width="280px" bind:value={query} />
	</div>
	<div class="min-h-0 overflow-y-auto">
		<div class="mx-auto flex max-w-[960px] flex-col gap-4 px-6 py-6">
			<PRTabs label="Goals" bind:value={tab} items={tabs} />
			{#if error}<p role="alert" class="m-0 text-[var(--ds-danger)]">{error}</p>{/if}
			{#if loaded && !shown.length}
				<EmptyState
					title={query ? 'No match' : tab === 'active' ? 'No goal under way' : tab === 'finished' ? 'None finished yet' : 'None cancelled'}
					text={query ? `No goal matches “${query}”.` : 'A goal is set up from an issue: open one from Issues and choose Set up goal.'}
				/>
			{:else}
				<ul class="m-0 flex list-none flex-col pl-0" aria-label="Goals list">
					{#each shown as g (g.id)}
						<li class="border-b border-border last:border-b-0">
							<a class="group/r grid grid-cols-[110px_minmax(0,1fr)_auto] items-center gap-x-4 rounded-[var(--ds-radius)] px-3 py-3 hover:bg-accent" href="{resolve('/local/goal')}?id={encodeURIComponent(g.id)}" data-testid="goal-row">
								<span><span class={pill(TONES[g.progress])}>{g.progress.replaceAll('_', ' ')}</span></span>
								<span class="flex min-w-0 flex-col gap-0.5">
									<span class="truncate text-[14px] group-hover/r:underline">{g.title}</span>
									<span class="flex min-w-0 items-center gap-2 text-[12px] text-muted-foreground">
										<span class="flex-none">{repo(g.cwd)}</span>
										{#if keys[g.issueId]}<span class="flex-none font-mono">{keys[g.issueId]}</span>{/if}
										{#if g.continuedById}<span class="flex-none">continued by a new goal</span>{/if}
									</span>
								</span>
								<span class="text-[12px] whitespace-nowrap text-muted-foreground" title={new Date(Number(g.updatedMs)).toLocaleString()}>{short(now - Number(g.updatedMs))} ago</span>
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
