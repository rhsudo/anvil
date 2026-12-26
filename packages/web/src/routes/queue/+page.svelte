<script lang="ts">
	import Title from '#lib/Title.svelte';
	import { resolve } from '$app/paths';
	import { onMount } from 'svelte';
	import { ConnectError } from '@connectrpc/connect';
	import { create } from '@bufbuild/protobuf';
	import {
		Banner,
		Button,
		CheckboxField,
		FilterChips,
		Icon,
		QueueList,
		SearchField,
		SelectField,
		Sheet,
		TextField,
		Toolbar,
		link,
		prKey,
		tabItem,
		tabs,
		type FilterChipData,
		type QueueGroup
	} from '@anvil/design-system';
	import { queue } from '#lib/api.ts';
	import { act, failures, store, visibleRows, watchQueue } from '#lib/queue.svelte.ts';
	import { LabelFilterSchema, type QueueFilters } from '../../client/anvil/v1/queue_pb.ts';
	import SyncLine from '#lib/SyncLine.svelte';
	import AdapterHint from '#lib/AdapterHint.svelte';
	import { forgejo, loadForgejo } from '#lib/forgejo.svelte.ts';
	import SnoozeMenu from '#lib/SnoozeMenu.svelte';
	import BriefingBar from '#lib/BriefingBar.svelte';
	import { assistant } from '#lib/mode.svelte.ts';
	import { localPrQuery, prParams } from '#lib/links.ts';
	import { queueRow } from '#lib/queueRows.ts';

	onMount(() => {
		const abort = new AbortController();
		void watchQueue(abort.signal);
		void loadForgejo();
		return () => abort.abort();
	});

	const s = $derived(store.snapshot);
	const f = $derived(s?.filters);
	/** A PR's page: a Local PR's by its url, a forge's by repository and number. */
	const prHref = (m: { url: string; repo: string; number: number } | undefined) => {
		const local = localPrQuery(m?.url ?? '');
		return local ? `${resolve('/local/pr')}?${local}` : resolve('/pr/[owner]/[repo]/[index]', prParams(m?.repo ?? '', m?.number ?? 0));
	};
	const rows = $derived(visibleRows(s).map(({ row, starred }) => queueRow(row, starred, prHref(row.member))));
	type Row = (typeof rows)[number];
	// The server sorts and groups; consecutive rows with one group key make a band, labelled and counted by the server.
	const groups = $derived.by(() => {
		const bands: QueueGroup<Row>[] = [];
		rows.forEach((row, i) => {
			const key = row.source.groupKey;
			const last = bands.at(-1);
			if (last && rows[i - 1]?.source.groupKey === key) last.rows.push(row);
			else {
				const g = s?.groups.find((x) => x.key === key);
				bands.push({ label: g?.label ?? key, count: g?.count, rows: [row] });
			}
		});
		return bands;
	});
	const grouped = $derived((f?.groupBy ?? 'none') !== 'none' && rows.some((r) => r.source.groupKey));
	const activeId = $derived(s?.views?.activeId ?? '');
	const active = $derived(s?.views?.views.find((v) => v.id === activeId));
	let actionError = $state('');
	let newView = $state('');
	let filtersOpen = $state(false);
	let expanded = $state<string | null>(null);
	let briefErrors = $state<Record<string, string>>({});

	// The search box follows the server's filters except while the user is in it, so a snapshot that predates the
	// last keystroke never rewrites what they typed.
	let query = $state('');
	let searching = $state(false);
	let typing: ReturnType<typeof setTimeout> | undefined;
	$effect(() => {
		const server = f?.query ?? '';
		if (typing === undefined && !searching) query = server;
	});

	async function run(call: () => Promise<unknown>) {
		try {
			await call();
			actionError = '';
		} catch (e) {
			actionError = ConnectError.from(e).rawMessage;
		}
	}

	function edit(change: Partial<QueueFilters>) {
		if (f) void run(() => queue.editViewFilters({ filters: { ...f, ...change } }));
	}
	const sortBy = (change: Partial<NonNullable<QueueFilters['sort']>>) => f?.sort && edit({ sort: { ...f.sort, ...change } });

	function search(value: string) {
		query = value;
		clearTimeout(typing);
		typing = setTimeout(() => {
			typing = undefined;
			edit({ query });
		}, 150);
	}

	async function brief(url: string) {
		try {
			await queue.brief({ url });
			briefErrors[url] = '';
		} catch (e) {
			briefErrors[url] = ConnectError.from(e).rawMessage;
		}
	}

	const view = (action: Parameters<typeof queue.viewAction>[0]['action']) => run(() => queue.viewAction({ action }));

	function saveView(event: SubmitEvent) {
		event.preventDefault();
		const name = newView.trim();
		if (!name) return;
		void view({ case: 'create', value: { name } }).then(() => (newView = ''));
	}

	function rename() {
		const name = active && prompt('Rename view', active.name);
		if (active && name) void view({ case: 'rename', value: { id: active.id, name } });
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
	const options = (pairs: [string, string][]) => pairs.map(([value, label]) => ({ value, label }));
	const within = options([0, 7, 14, 30, 90, 180, 365].map((d) => [String(d), d ? `${d} days` : 'Any time']));
	const viewTab = `${tabItem} aria-[current=page]:border-primary aria-[current=page]:font-medium aria-[current=page]:text-foreground`;
</script>

<Title page="Pull requests" />

<div class="grid h-full min-h-0 grid-rows-[auto_auto_auto_auto_minmax(0,1fr)_auto]">
	<Toolbar title="Pull requests" sub={s ? `${rows.length} of ${s.total}` : undefined}>
		<div class="contents" onfocusin={() => (searching = true)} onfocusout={() => (searching = false)}>
			<SearchField label="Search" placeholder="Search title, number, author…" value={query} oninput={search} />
		</div>
		<Button onclick={() => (filtersOpen = true)}><Icon name="filter" size={12} />Filters{#if s?.chips.length}<span class="font-mono">{s.chips.length}</span>{/if}</Button>
		<SyncLine snapshot={s} quiet={forgejo.setUp === false} onrefresh={() => run(() => queue.refresh({}))} />
	</Toolbar>

	{#if s?.views}
		<nav aria-label="Saved views" class="{tabs} items-center">
			<button type="button" class={viewTab} aria-current={activeId === '' ? 'page' : undefined} onclick={() => view({ case: 'activate', value: '' })}>Queue</button>
			{#each s.views.views as v (v.id)}
				<button type="button" class={viewTab} aria-current={v.id === activeId ? 'page' : undefined} onclick={() => view({ case: 'activate', value: v.id })}>
					{v.name} ({s.views.counts[v.id] ?? 0}){s.views.modified.includes(v.id) ? ' •' : ''}
				</button>
			{/each}
			{#if active}
				<span class="mx-1 h-4 w-px bg-border" aria-hidden="true"></span>
				<span class="flex items-center" role="group" aria-label={`View ${active.name}`}>
					{#if s.views.modified.includes(active.id)}
						<button type="button" class={link} onclick={() => view({ case: 'update', value: active.id })}>Update view</button>
						<button type="button" class={link} onclick={() => view({ case: 'reset', value: active.id })}>Reset</button>
					{/if}
					<button type="button" class={link} onclick={rename}>Rename</button>
					<button type="button" class={link} onclick={() => view({ case: 'duplicate', value: active.id })}>Duplicate</button>
					<button type="button" class={link} onclick={() => view({ case: 'move', value: { id: active.id, offset: -1 } })}>Move up</button>
					<button type="button" class={link} onclick={() => view({ case: 'move', value: { id: active.id, offset: 1 } })}>Move down</button>
					<button type="button" class={link} onclick={() => view({ case: 'delete', value: active.id })}>Delete view</button>
				</span>
			{/if}
			<form onsubmit={saveView} class="ml-auto flex items-center gap-1.5">
				<input class="h-6 w-40 rounded-[var(--ds-radius)] border border-border bg-background px-2 font-sans text-[12px] text-foreground placeholder:text-muted-foreground" aria-label="New view name" placeholder="Save as view…" maxlength="60" bind:value={newView} />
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
				onRemove={(chip: FilterChipData) => run(() => queue.clearQueueFilter({ key: chip.key }))}
				onClear={() => run(() => queue.clearQueueFilter({ key: '' }))}
			/>
		{:else if s}
			<p class="flex h-[30px] items-center border-b border-[var(--ds-line)] px-3 font-sans text-[12px] text-muted-foreground">All PRs · {rows.length} of {s.total}</p>
		{/if}
	</div>

	<div>
		{#if forgejo.setUp === false}<AdapterHint text="Remote pull requests come from the Forgejo adapter. Local PRs open from Local." section="forgejo" />{/if}
		{#if store.streamError}<Banner tone="danger" icon="alert">Queue updates stopped: {store.streamError}. Retrying…</Banner>{/if}
		{#if actionError}<Banner tone="danger" icon="alert">{actionError}</Banner>{/if}
		{#each failures() as p (p.id)}<Banner tone="danger" icon="alert">{p.error}</Banner>{/each}
		{#if f && s && assistant()}<div class="px-3 py-2 empty:hidden"><BriefingBar {s} {edit} /></div>{/if}
	</div>

	{#if f && s}
		<QueueList
			{sorts}
			{rows}
			{groups}
			{grouped}
			briefings={assistant()}
			sort={{ key: f.sort?.key ?? 'priority', dir: f.sort?.direction === 'desc' ? 'desc' : 'asc' }}
			onSort={(next: { key: string; dir: 'asc' | 'desc' }) => sortBy({ key: next.key, direction: next.dir })}
			{expanded}
			onExpand={(row: Row) => (expanded = expanded === prKey(row) ? null : prKey(row))}
			onStar={(row: Row) => act({ url: row.source.member?.url ?? '', field: 'starred', value: !row.starred }, () => queue.setStarred({ urls: [row.source.member?.url ?? ''], starred: !row.starred }))}
			emptyTitle={s.sync?.status === 'checking' ? 'Loading…' : 'No PRs match.'}
		>
			{#snippet actions(row: Row)}
				{#if row.source.member}
					{@const m = row.source.member}
					<SnoozeMenu member={m} login={s.login} />
					<button type="button" class={link} onclick={() => act({ url: m.url, field: 'muted', value: true }, () => queue.setMuted({ urls: [m.url], muted: true }))}>Mute</button>
				{/if}
			{/snippet}
			{#snippet briefingDetail(row: Row)}
				{@const b = row.briefing}
				{@const url = row.source.member?.url ?? ''}
				<div class="flex items-center gap-2 font-sans text-[12px] text-muted-foreground">
					{#if b?.model}<span>Briefing model: {b.model}</span>{/if}
					<Button disabled={b?.status === 'generating' || b?.status === 'queued'} onclick={() => brief(url)}>{b?.summary || b?.error ? 'Brief again' : 'Brief'}</Button>
					{#if briefErrors[url]}<span role="alert" class="text-[var(--ds-danger)]">{briefErrors[url]}</span>{/if}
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
										<button type="button" class={link} onclick={() => act({ url: m.url, field: 'snoozed', value: false }, () => queue.unsnooze({ urls: [m.url] }))}>Unsnooze</button>
									{:else}
										<button type="button" class={link} onclick={() => act({ url: m.url, field: 'muted', value: false }, () => queue.setMuted({ urls: [m.url], muted: false }))}>Unmute</button>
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
				<SelectField
					label="Show"
					value={f.involvement}
					onchange={(v: string) => edit({ involvement: v })}
					options={options([
						['all', 'All'],
						['mine', 'Mine'],
						['review', 'Review requested'],
						['authored', 'Authored'],
						['response', 'Needs my response']
					])}
				/>
				<SelectField label="Author" value={f.author} onchange={(v: string) => edit({ author: v })} options={options([['all', 'Anyone'], ...(s.options?.authors ?? []).map((a): [string, string] => [a, a])])} />
				<SelectField label="Repository" value={f.repo} onchange={(v: string) => edit({ repo: v, repos: [] })} options={options([['all', 'All'], ...(s.options?.repos ?? []).map((r): [string, string] => [r, r])])} />
				<SelectField
					label="Label"
					value={f.labels?.unlabelled ? '-' : (f.labels?.names[0] ?? '')}
					onchange={(v: string) =>
						// A message, not a plain object: the filters it joins are one, and protobuf-es refuses a plain nested value.
						edit({ labels: create(LabelFilterSchema, { names: v && v !== '-' ? [v] : [], match: 'any', unlabelled: v === '-' }) })}
					options={options([['', 'Any'], ['-', 'No labels'], ...(s.options?.labels ?? []).map((l): [string, string] => [l, l])])}
				/>
				<SelectField label="Status" value={f.status} onchange={(v: string) => edit({ status: v })} options={options([['all', 'All'], ['ready', 'Ready'], ['draft', 'Draft']])} />
				<SelectField label="Read" value={f.readStatus} onchange={(v: string) => edit({ readStatus: v })} options={options([['all', 'All'], ['unread', 'Unread'], ['read', 'Read']])} />
				<SelectField label="Conflicts" value={f.merge} onchange={(v: string) => edit({ merge: v })} options={options([['all', 'Any'], ['conflicts', 'Has conflicts']])} />
				<TextField label="Target branch" value={f.targetBranch} placeholder="release/*" onchange={(v: string) => edit({ targetBranch: v })} />
				<SelectField label="Updated within" value={String(f.updatedWithin)} onchange={(v: string) => edit({ updatedWithin: Number(v) })} options={within} />
				<SelectField label="Created within" value={String(f.createdWithin)} onchange={(v: string) => edit({ createdWithin: Number(v) })} options={within} />
				<CheckboxField label="Starred only" checked={f.starredOnly} onchange={(v: boolean) => edit({ starredOnly: v })} />
			</div>
			<h3 class="mt-4 mb-2 font-sans text-[12px] text-muted-foreground">Arrange</h3>
			<div class="grid grid-cols-2 gap-3">
				<SelectField
					label="Sort"
					value={f.sort?.key ?? 'priority'}
					onchange={(v: string) => sortBy({ key: v })}
					options={options([
						['priority', 'Priority'],
						['updated', 'Updated'],
						['created', 'Created'],
						['size', 'Size'],
						['status', 'Review status'],
						['author', 'Author'],
						['repo', 'Repository'],
						['title', 'Title']
					])}
				/>
				<SelectField label="Direction" value={f.sort?.direction ?? 'asc'} onchange={(v: string) => sortBy({ direction: v })} options={options([['asc', 'Ascending'], ['desc', 'Descending']])} />
				<CheckboxField label="Starred first" checked={f.sort?.starredFirst ?? false} onchange={(v: boolean) => sortBy({ starredFirst: v })} />
				<SelectField label="Group" value={f.groupBy || 'none'} onchange={(v: string) => edit({ groupBy: v })} options={options([['none', 'None'], ['action', 'Action'], ['repository', 'Repository']])} />
			</div>
			{#snippet footer()}
				<Button onclick={() => run(() => queue.clearQueueFilter({ key: '' }))}>Clear all</Button>
				<span class="flex-1"></span>
				<Button variant="primary" onclick={() => (filtersOpen = false)}>Done</Button>
			{/snippet}
		</Sheet>
	{/if}
</div>
