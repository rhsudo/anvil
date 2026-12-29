<!--
	The Goals page on a phone: its three tabs with their counts, the search in the top bar, and a row for each goal.
	Its behaviour is state.svelte.ts's.
-->
<script lang="ts">
	import { resolve } from '$app/paths';
	import { EmptyState, Icon, phone } from '@anvil/design-system';
	import { GOAL_TONES, goalWords } from '#lib/board.ts';
	import { short } from '#lib/duration.ts';
	import { assistant, mode } from '#lib/mode.svelte.ts';
	import TopBar from '#lib/shell/TopBar.svelte';
	import { folderName } from '#lib/terminals.svelte.ts';
	import Title from '#lib/Title.svelte';
	import { Mode } from '../../client/anvil/v1/settings_pb.ts';
	import type { GoalsPage } from './state.svelte.ts';

	let { goals }: { goals: GoalsPage } = $props();

	/** The phone's tags have no colour for merged: a done goal is a good one. */
	const tone = (state: string) => (state === 'done' ? 'ok' : GOAL_TONES[state]) as Parameters<typeof phone.tag>[0];

	let searchOpen = $state(false);
	const searchShows = $derived(searchOpen || !!goals.query);
	function toggleSearch() {
		if (searchShows) goals.query = '';
		searchOpen = !searchShows;
	}
</script>

<Title page="Goals" />

{#if assistant()}
	<TopBar>
		<button type="button" class={phone.iconBtn} aria-label="Search" aria-expanded={searchShows} onclick={toggleSearch}><Icon name={searchShows ? 'close' : 'search'} size={22} /></button>
	</TopBar>
	<div class="flex h-full min-h-0 flex-col">
		{#if searchShows}
			<div class="flex-none border-b border-border bg-sidebar px-4 py-2">
				<label class={phone.search}>
					<Icon name="search" size={18} />
					<input
						type="search"
						class={phone.searchInput}
						aria-label="Search goals"
						placeholder="Title or issue key"
						bind:value={goals.query}
						{@attach (el: HTMLElement) => {
							if (searchOpen) el.focus();
						}}
					/>
				</label>
			</div>
		{/if}
		<nav class={phone.sections} aria-label="Goals">
			{#each goals.tabs as t (t.id)}
				<button type="button" class={phone.section} aria-current={t.id === goals.tab ? 'page' : undefined} onclick={() => (goals.tab = t.id)}>{t.label} {#if goals.loaded}<small class={phone.sectionCount}>{t.count}</small>{/if}</button>
			{/each}
		</nav>
		<div class="min-h-0 flex-1 overflow-y-auto">
			{#if goals.error}<p role="alert" class="px-4 py-2 font-sans text-[14px] text-[var(--ds-danger)] [overflow-wrap:anywhere]">{goals.error}</p>{/if}
			{#if !goals.loaded}
				{#if !goals.error}<p class="px-4 py-3 font-sans text-[14px] text-muted-foreground" role="status">Loading…</p>{/if}
			{:else if !goals.shown.length}
				<EmptyState title={goals.empty.title} text={goals.empty.text} />
			{:else}
				<ul aria-label="Goals list">
					{#each goals.shown as g (g.id)}
						<li>
							<a class={phone.row()} href="{resolve('/local/goal')}?id={encodeURIComponent(g.id)}" data-testid="goal-row">
								<span class={phone.rowText}>
									<span class="{phone.rowTitle} [overflow-wrap:anywhere]">{g.title}</span>
									<span class={phone.rowSub}>{[goals.keys[g.issueId], folderName(g.cwd), `${short(goals.now - Number(g.updatedMs))} ago`, g.continuedById && 'continued by a new goal'].filter(Boolean).join(' · ')}</span>
								</span>
								<span class={phone.tag(tone(g.state))}>{goalWords(g.state)}</span>
							</a>
						</li>
					{/each}
				</ul>
			{/if}
		</div>
	</div>
{:else if mode.known}
	<EmptyState
		title={mode.current === Mode.PAIR ? 'Goals are hidden in Pair mode.' : 'Goals are hidden in Quiet mode.'}
		text="They are kept, and show again in Assistant mode."
	/>
{/if}
