<!--
	What the phone's Issues page does with a lane or a milestone: its menu, and the sheet that makes one or changes its name,
	goal or due day. A lane moves with Move up and Move down: nothing is dragged. Its behaviour is state.svelte.ts's.
-->
<script lang="ts">
	import { resolve } from '$app/paths';
	import { PhoneRow, PhoneSheet, PhoneTextField, phone, press } from '@anvil/design-system';
	import { folderName } from '#lib/terminals.svelte.ts';
	import type { Edit, IssuesPage } from './state.svelte.ts';

	/** What is open: a repository's menu, or with an `id` one of its lanes' (or a milestone's). */
	let { issues, menu = $bindable() }: { issues: IssuesPage; menu?: { repo: string; id?: bigint } } = $props();

	const noun = $derived(issues.noun.toLowerCase());
	const lanes = $derived(menu ? issues.liveLanes(menu.repo) : []);
	const at = $derived(lanes.findIndex((l) => l.id === menu?.id));
	/** Undefined for a repository's menu, and once the lane is archived or the milestone completed, which closes its menu. */
	const lane = $derived(lanes[at]);
	const archived = $derived(menu ? issues.archivedOf(menu.repo) : []);

	const TITLES: Record<Edit['what'], (noun: string) => string> = {
		new: (n) => `New ${n}`,
		name: (n) => `Rename ${n}`,
		goal: (n) => `${n[0].toUpperCase()}${n.slice(1)} goal`,
		due: () => 'Due date'
	};
	function edit(what: Edit['what'], value = '') {
		if (!menu) return;
		issues.edit({ repo: menu.repo, id: menu.id, what, value }, what === 'new' ? menu.repo : undefined);
		menu = undefined;
	}
	const close = (open: boolean) => {
		if (!open) menu = undefined;
	};
</script>

<!-- A sheet covers the page, so what Anvil refused shows in it. -->
{#snippet refused()}
	{#if issues.error}<p role="alert" class="px-4 py-2 text-[14px] text-[var(--ds-danger)] [overflow-wrap:anywhere]">{issues.error}</p>{/if}
{/snippet}

<PhoneSheet title={lane?.name ?? ''} flush bind:open={() => !!lane, close}>
	{#if menu && lane}
		{@const l = lane}
		{@const key = issues.key(menu.repo, l.name)}
		{@const parked = issues.inLane('parked', menu.repo, l.name).length}
		{@render refused()}
		<p class="px-4 pb-2 text-[13px] text-muted-foreground" data-testid="lane-place">{at + 1} of {lanes.length} · {l.done} of {l.total} done</p>
		{#if l.goal}<p class="max-h-40 overflow-y-auto border-b border-border px-4 pb-3 whitespace-pre-wrap [overflow-wrap:anywhere]" data-testid="lane-goal-text">{l.goal}</p>{/if}
		{#if !issues.byMilestone}<PhoneRow one title="Open lane" icon="target" href="{resolve('/lane')}?id={l.id}" />{/if}
		{#if parked}
			<PhoneRow
				one
				title="Show {parked} parked"
				icon="archive"
				onclick={() => {
					issues.showIn('parked');
					issues.unfold(key);
					menu = undefined;
				}}
			/>
		{/if}
		<PhoneRow one title="Rename" onclick={() => edit('name', l.name)} />
		<PhoneRow one title="Goal" onclick={() => edit('goal', l.goal)} />
		{#if issues.byMilestone}
			<PhoneRow one title="Due date" onclick={() => edit('due', l.due)} />
			{#if l.due}<PhoneRow one title="Clear due date" disabled={issues.busy} onclick={press(() => issues.clearDue(l))} />{/if}
		{/if}
		{#if at > 0}<PhoneRow one title="Move up" disabled={issues.busy} onclick={press(() => issues.move(l, at - 1))} />{/if}
		{#if at < lanes.length - 1}<PhoneRow one title="Move down" disabled={issues.busy} onclick={press(() => issues.move(l, at + 1))} />{/if}
		{#if issues.byMilestone}<PhoneRow one title="Mark complete" sub={l.done < l.total ? `${l.total - l.done} open` : undefined} disabled={issues.busy} onclick={press(() => issues.complete(l))} />{/if}
		{#if !issues.byMilestone}<PhoneRow one title="Archive" sub={l.done < l.total ? `${l.total - l.done} open` : undefined} tone="danger" disabled={issues.busy} onclick={press(() => issues.archive(l))} />{/if}
	{/if}
</PhoneSheet>

<PhoneSheet title={menu ? folderName(menu.repo) : ''} flush bind:open={() => !!menu && menu.id === undefined, close}>
	{#if menu}
		{@render refused()}
		<p class="px-4 pb-2 font-mono text-[13px] text-muted-foreground [overflow-wrap:anywhere]">{menu.repo}</p>
		<PhoneRow one title="New lane" icon="plus" onclick={() => edit('new')} />
		{#if issues.orchestrating(menu.repo)}<PhoneRow one title="Orchestrating" sub="Its session keeps the queue filled" icon="queue" href="{resolve('/work')}#{encodeURIComponent(menu.repo)}" />{/if}
		{#if archived.length}
			<section aria-label="Archived lanes">
				<h3 class="{phone.heading} px-4 pt-5 pb-2">Archived lanes ({archived.length})</h3>
				{#each archived as a (a.id)}
					<PhoneRow one title={a.name} sub="{a.done} of {a.total}">
						{#snippet right()}<button type="button" class={phone.btn('default', true)} aria-label="Restore {a.name}" disabled={issues.busy} onclick={press(() => issues.restore(a))}>Restore</button>{/snippet}
					</PhoneRow>
				{/each}
			</section>
		{/if}
	{/if}
</PhoneSheet>

<PhoneSheet title={issues.editing ? TITLES[issues.editing.what](noun) : ''} flush bind:open={() => !!issues.editing, (open: boolean) => void (open || issues.cancelEdit())}>
	{#if issues.editing}
		{@const e = issues.editing}
		<form
			onsubmit={press(() => issues.save())}
		>
			{#if e.what === 'goal'}
				<PhoneTextField label="Goal" help="Markdown. Its first line shows under the name." multiline bind:value={e.value} />
			{:else if e.what === 'due'}
				<!-- Required: a half-typed date reads as empty, and must not clear the day. The menu clears it. -->
				<div class={phone.field(true)}>
					<label for="milestone-due" class={phone.fieldLabel}>Due</label>
					<input id="milestone-due" type="date" required class="{phone.input()} appearance-none" bind:value={e.value} />
				</div>
			{:else}
				<PhoneTextField label="Name" autocomplete="off" bind:value={e.value} />
			{/if}
			{@render refused()}
			<div class="px-4 pt-3"><button type="submit" class="{phone.btn('primary')} w-full" disabled={issues.busy}>Save</button></div>
		</form>
	{/if}
</PhoneSheet>
