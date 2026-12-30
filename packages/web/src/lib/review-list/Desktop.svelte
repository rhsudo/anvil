<!-- The Review list on a computer: the queue with its saved views, briefings and Filters sheet. Its behaviour is state.svelte.ts's. -->
<script lang="ts">
	import Title from '#lib/Title.svelte';
	import {
		Banner,
		Button,
		CheckboxField,
		FilterChips,
		Icon,
		press,
		QueueList,
		SearchField,
		SelectField,
		Sheet,
		TextField,
		Toolbar,
		link,
		tabItem,
		tabs,
		type FilterChipData
	} from '@anvil/design-system';
	import SyncLine from '#lib/SyncLine.svelte';
	import AdapterHint from '#lib/AdapterHint.svelte';
	import SnoozeMenu from '#lib/SnoozeMenu.svelte';
	import BriefingBar from '#lib/BriefingBar.svelte';
	import { assistant } from '#lib/mode.svelte.ts';
	import { prHref, type Choice, type ReviewList, type Row } from './state.svelte.ts';

	let { list }: { list: ReviewList } = $props();

	const { s, f, rows, groups, grouped, activeId, active } = $derived(list);
	let filtersOpen = $state(false);

	async function rename() {
		const name = active && prompt('Rename view', active.name);
		if (name) await list.rename(name);
	}

	const sorts = [
		{ key: 'priority', label: 'Priority' },
		{ key: 'updated', label: 'Updated' },
		{ key: 'title', label: 'Title' },
		{ key: 'repo', label: 'Repo' },
		{ key: 'author', label: 'Author' },
		{ key: 'status', label: 'Review' },
		{ key: 'size', label: 'Size' }
	];
	const viewTab = `${tabItem} aria-[current=page]:border-primary aria-[current=page]:font-medium aria-[current=page]:text-foreground`;
</script>

{#snippet select(c: Choice)}<SelectField label={c.label} value={c.value} onchange={c.set} options={c.options} />{/snippet}

<Title page="Pull requests" />

<div class="grid h-full min-h-0 grid-rows-[auto_auto_auto_auto_minmax(0,1fr)_auto]">
	<Toolbar title="Pull requests" sub={s ? `${rows.length} of ${s.total}` : undefined}>
		<div class="contents" onfocusin={() => (list.searching = true)} onfocusout={() => (list.searching = false)}>
			<SearchField label="Search" placeholder="Search title, number, author…" value={list.query} oninput={list.search} />
		</div>
		<Button onclick={() => (filtersOpen = true)}><Icon name="filter" size={12} />Filters{#if s?.chips.length}<span class="font-mono">{s.chips.length}</span>{/if}</Button>
		<SyncLine snapshot={s} quiet={list.noForge} onrefresh={list.refresh} />
	</Toolbar>

	{#if s?.views}
		<nav aria-label="Saved views" class="{tabs} items-center">
			<button type="button" class={viewTab} aria-current={activeId === '' ? 'page' : undefined} onclick={press(() => list.view({ case: 'activate', value: '' }))}>Queue</button>
			{#each s.views.views as v (v.id)}
				<button type="button" class={viewTab} aria-current={v.id === activeId ? 'page' : undefined} onclick={press(() => list.view({ case: 'activate', value: v.id }))}>
					{v.name} ({s.views.counts[v.id] ?? 0}){s.views.modified.includes(v.id) ? ' •' : ''}
				</button>
			{/each}
			{#if active}
				<span class="mx-1 h-4 w-px bg-border" aria-hidden="true"></span>
				<span class="flex items-center" role="group" aria-label={`View ${active.name}`}>
					{#if list.modified}
						<button type="button" class={link} onclick={press(() => list.view({ case: 'update', value: active.id }))}>Update view</button>
						<button type="button" class={link} onclick={press(() => list.view({ case: 'reset', value: active.id }))}>Reset</button>
					{/if}
					<button type="button" class={link} onclick={press(rename)}>Rename</button>
					<button type="button" class={link} onclick={press(() => list.view({ case: 'duplicate', value: active.id }))}>Duplicate</button>
					<button type="button" class={link} onclick={press(() => list.view({ case: 'move', value: { id: active.id, offset: -1 } }))}>Move up</button>
					<button type="button" class={link} onclick={press(() => list.view({ case: 'move', value: { id: active.id, offset: 1 } }))}>Move down</button>
					<button type="button" class={link} onclick={press(() => list.view({ case: 'delete', value: active.id }))}>Delete view</button>
				</span>
			{/if}
			<form onsubmit={press(() => list.saveView())} class="ml-auto flex items-center gap-1.5">
				<input class="h-6 w-40 rounded-[var(--ds-radius)] border border-border bg-background px-2 font-sans text-[12px] text-foreground placeholder:text-muted-foreground" aria-label="New view name" placeholder="Save as view…" maxlength="60" bind:value={list.newView} />
				<Button type="submit">Save view</Button>
			</form>
		</nav>
	{:else}
		<span></span>
	{/if}

	<div data-testid="description">
		{#if s?.chips.length}
			<FilterChips
				chips={s.chips.map((c) => ({ key: c.key, label: c.label }))}
				shown={rows.length}
				total={s.total}
				onRemove={(chip: FilterChipData) => list.clear(chip.key)}
				onClear={() => list.clear()}
			/>
		{:else if s}
			<p class="flex h-[30px] items-center border-b border-[var(--ds-line)] px-3 font-sans text-[12px] text-muted-foreground">All PRs · {rows.length} of {s.total}</p>
		{/if}
	</div>

	<div>
		{#if list.noForge}<AdapterHint text="Remote pull requests come from the Forgejo adapter. Local PRs open from Local." section="forgejo" />{/if}
		{#if list.streamError}<Banner tone="danger" icon="alert">Queue updates stopped: {list.streamError}. Retrying…</Banner>{/if}
		{#if list.actionError}<Banner tone="danger" icon="alert">{list.actionError}</Banner>{/if}
		{#each list.failures() as p (p.id)}<Banner tone="danger" icon="alert">{p.error}</Banner>{/each}
		{#if f && s && assistant()}<div class="px-3 py-2 empty:hidden"><BriefingBar {list} /></div>{/if}
	</div>

	{#if f && s}
		<QueueList
			{sorts}
			{rows}
			{groups}
			{grouped}
			briefings={assistant()}
			sort={{ key: f.sort?.key ?? 'priority', dir: f.sort?.direction === 'desc' ? 'desc' : 'asc' }}
			onSort={(next: { key: string; dir: 'asc' | 'desc' }) => list.sortBy({ key: next.key, direction: next.dir })}
			expanded={list.expanded}
			onExpand={list.toggleBriefing}
			onStar={list.star}
			emptyTitle={s.sync?.status === 'checking' ? 'Loading…' : 'No PRs match.'}
		>
			{#snippet actions(row: Row)}
				{#if row.source.member}
					{@const m = row.source.member}
					<SnoozeMenu member={m} login={s.login} />
					<button type="button" class={link} onclick={() => list.mute(m.url, true)}>Mute</button>
				{/if}
			{/snippet}
			{#snippet briefingDetail(row: Row)}
				{@const b = row.briefing}
				{@const url = row.source.member?.url ?? ''}
				<div class="flex items-center gap-2 font-sans text-[12px] text-muted-foreground">
					{#if b?.model}<span>Briefing model: {b.model}</span>{/if}
					<Button disabled={b?.status === 'generating' || b?.status === 'queued'} onclick={press(() => list.brief(row))}>{b?.summary || b?.error ? 'Brief again' : 'Brief'}</Button>
					{#if list.briefErrors[url]}<span role="alert" class="text-[var(--ds-danger)]">{list.briefErrors[url]}</span>{/if}
				</div>
			{/snippet}
		</QueueList>

		<div class="flex flex-col border-t border-border font-sans text-[12px]">
			{#each [{ name: 'Snoozed', list: s.snoozed, testid: 'snoozed' }, { name: 'Muted', list: s.muted, testid: 'muted' }] as group (group.testid)}
				<details class="border-b border-[var(--ds-line)] px-3 py-1.5">
					<summary class="cursor-pointer text-muted-foreground hover:text-foreground">{group.name} ({group.list.length})</summary>
					<ul data-testid={group.testid} class="mt-1 flex max-h-40 flex-col overflow-y-auto">
						{#each group.list as p (p.member?.url)}
							{@const m = p.member}
							{#if m}
								<li class="flex h-7 items-center gap-2">
									<!-- eslint-disable-next-line svelte/no-navigation-without-resolve -- prHref resolves the route; only a Local PR's query differs -->
									<a class="truncate hover:underline" href={prHref(m)}>{m.title}</a>
									<span class="font-mono text-[11px] text-muted-foreground">#{m.number}{'wakes' in p && p.wakes ? ` · ${p.wakes}` : ''}</span>
									<span class="flex-1"></span>
									{#if group.testid === 'snoozed'}
										<button type="button" class={link} onclick={() => list.unsnooze(m.url)}>Unsnooze</button>
									{:else}
										<button type="button" class={link} onclick={() => list.mute(m.url, false)}>Unmute</button>
									{/if}
								</li>
							{/if}
						{/each}
					</ul>
				</details>
			{/each}
		</div>

		<Sheet bind:open={filtersOpen} title="Filters">
			<div class="grid grid-cols-2 gap-3">
				{#each list.filterBy as c (c.label)}{@render select(c)}{/each}
				<TextField label="Target branch" value={f.targetBranch} placeholder="release/*" onchange={(v: string) => list.edit({ targetBranch: v })} />
				{#each list.dates as c (c.label)}{@render select(c)}{/each}
				<CheckboxField label="Starred only" checked={f.starredOnly} onchange={(v: boolean) => list.edit({ starredOnly: v })} />
			</div>
			<h3 class="mt-4 mb-2 font-sans text-[12px] text-muted-foreground">Arrange</h3>
			<div class="grid grid-cols-2 gap-3">
				{#each list.sorting as c (c.label)}{@render select(c)}{/each}
				<CheckboxField label="Starred first" checked={f.sort?.starredFirst ?? false} onchange={(v: boolean) => list.sortBy({ starredFirst: v })} />
				{@render select(list.grouping)}
			</div>
			{#snippet footer()}
				<Button onclick={press(() => list.clear())}>Clear all</Button>
				<span class="flex-1"></span>
				<Button variant="primary" onclick={() => (filtersOpen = false)}>Done</Button>
			{/snippet}
		</Sheet>
	{/if}
</div>
