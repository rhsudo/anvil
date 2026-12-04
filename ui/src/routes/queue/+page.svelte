<script lang="ts">
	import { resolve } from '$app/paths';
	import { onMount } from 'svelte';
	import { queue } from '#lib/api.ts';
	import { act, failures, store, visibleRows, watchQueue } from '#lib/queue.svelte.ts';
	import QueueRowView from '#lib/QueueRow.svelte';
	import { ConnectError } from '@connectrpc/connect';
	import { create } from '@bufbuild/protobuf';
	import { LabelFilterSchema, type QueueFilters } from '../../client/anvil/v1/queue_pb.ts';
	import { field, ghost, primary } from '#lib/ui.ts';
	import SyncLine from '#lib/SyncLine.svelte';
	import BriefingBar from '#lib/BriefingBar.svelte';
	import { prParams } from '#lib/links.ts';

	const tab =
		'rounded-md px-2.5 py-1 text-[length:var(--type-control)] text-muted-foreground hover:bg-accent aria-[current=page]:bg-accent aria-[current=page]:font-medium aria-[current=page]:text-foreground';
	const filterLabel = 'flex items-center gap-1.5 text-[length:var(--type-caption)] text-muted-foreground';
	const alert = 'rounded-md border border-destructive/40 bg-destructive/10 px-3 py-2 text-destructive';

	onMount(() => {
		const abort = new AbortController();
		void watchQueue(abort.signal);
		return () => abort.abort();
	});

	const s = $derived(store.snapshot);
	const f = $derived(s?.filters);
	const rows = $derived(visibleRows(s));
	const activeId = $derived(s?.views?.activeId ?? '');
	const active = $derived(s?.views?.views.find((v) => v.id === activeId));
	let actionError = $state('');
	let newView = $state('');
	let query = $state('');
	let typing: ReturnType<typeof setTimeout> | undefined;
	let searchBox: HTMLInputElement | undefined = $state();

	// The search box follows the server's filters except while the user is in it, so a snapshot that predates the
	// last keystroke never rewrites what they typed.
	$effect(() => {
		const server = f?.query ?? '';
		if (typing === undefined && document.activeElement !== searchBox) query = server;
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

	function search() {
		clearTimeout(typing);
		typing = setTimeout(() => {
			typing = undefined;
			edit({ query });
		}, 150);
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

	const within = [0, 7, 14, 30, 90, 180, 365];
	const target = (e: Event) => (e.currentTarget as HTMLInputElement | HTMLSelectElement).value;
</script>

<main class="flex flex-col gap-4">
	<div class="flex items-baseline justify-between gap-4">
	<h1 class="text-[length:var(--type-page-title)] font-semibold">Queue</h1>
	<SyncLine snapshot={s} onrefresh={() => run(() => queue.refresh({}))} />
	</div>
	{#if store.streamError}<p role="alert" class={alert}>Queue updates stopped: {store.streamError}. Retrying…</p>{/if}
	{#if actionError}<p role="alert" class={alert}>{actionError}</p>{/if}
	{#each failures() as p (p.id)}<p role="alert" class={alert}>{p.error}</p>{/each}

	{#if s?.views}
		<nav aria-label="Saved views" class="flex flex-wrap items-center gap-1 border-b pb-3">
			<button type="button" class={tab} aria-current={activeId === '' ? 'page' : undefined} onclick={() => view({ case: 'activate', value: '' })}
				>Queue</button
			>
			{#each s.views.views as v (v.id)}
				<button type="button" class={tab} aria-current={v.id === activeId ? 'page' : undefined} onclick={() => view({ case: 'activate', value: v.id })}>
					{v.name} ({s.views.counts[v.id] ?? 0}){s.views.modified.includes(v.id) ? ' •' : ''}
				</button>
			{/each}
			<form onsubmit={saveView} class="ml-auto flex items-center gap-2">
				<input class={field} aria-label="New view name" placeholder="Save as view…" maxlength="60" bind:value={newView} />
				<button type="submit" class={primary}>Save view</button>
			</form>
		</nav>
		{#if active}
			<div class="flex flex-wrap gap-1" role="group" aria-label={`View ${active.name}`}>
				{#if s.views.modified.includes(active.id)}
					<button type="button" class={ghost} onclick={() => view({ case: 'update', value: active.id })}>Update view</button>
					<button type="button" class={ghost} onclick={() => view({ case: 'reset', value: active.id })}>Reset</button>
				{/if}
				<button type="button" class={ghost} onclick={rename}>Rename</button>
				<button type="button" class={ghost} onclick={() => view({ case: 'duplicate', value: active.id })}>Duplicate</button>
				<button type="button" class={ghost} onclick={() => view({ case: 'move', value: { id: active.id, offset: -1 } })}>Move up</button>
				<button type="button" class={ghost} onclick={() => view({ case: 'move', value: { id: active.id, offset: 1 } })}>Move down</button>
				<button type="button" class={ghost} onclick={() => view({ case: 'delete', value: active.id })}>Delete view</button>
			</div>
		{/if}
	{/if}

	{#if f && s}
		<form class="flex flex-wrap items-center gap-x-4 gap-y-2 rounded-lg border bg-card p-3" aria-label="Filters" onsubmit={(e) => e.preventDefault()}>
			<input type="search" class="{field} w-64" aria-label="Search" placeholder="Search title, number, author…" bind:this={searchBox} bind:value={query} oninput={search} />
			<label class={filterLabel}
				>Show
				<select class={field} aria-label="Show" value={f.involvement} onchange={(e) => edit({ involvement: target(e) })}>
					<option value="all">All</option>
					<option value="mine">Mine</option>
					<option value="review">Review requested</option>
					<option value="authored">Authored</option>
					<option value="response">Needs my response</option>
				</select>
			</label>
			<label class={filterLabel}
				>Author
				<select class={field} aria-label="Author" value={f.author} onchange={(e) => edit({ author: target(e) })}>
					<option value="all">Anyone</option>
					{#each s.options?.authors ?? [] as a (a)}<option value={a}>{a}</option>{/each}
				</select>
			</label>
			<label class={filterLabel}
				>Repository
				<select class={field} aria-label="Repository" value={f.repo} onchange={(e) => edit({ repo: target(e), repos: [] })}>
					<option value="all">All</option>
					{#each s.options?.repos ?? [] as r (r)}<option value={r}>{r}</option>{/each}
				</select>
			</label>
			<label class={filterLabel}
				>Label
				<select
					class={field}
					aria-label="Label"
					value={f.labels?.unlabelled ? '-' : (f.labels?.names[0] ?? '')}
					onchange={(e) => {
						const v = target(e);
						// A message, not a plain object: the filters it joins are one, and protobuf-es refuses a plain nested value.
						edit({ labels: create(LabelFilterSchema, { names: v && v !== '-' ? [v] : [], match: 'any', unlabelled: v === '-' }) });
					}}
				>
					<option value="">Any</option>
					<option value="-">No labels</option>
					{#each s.options?.labels ?? [] as l (l)}<option value={l}>{l}</option>{/each}
				</select>
			</label>
			<label class={filterLabel}
				>Status
				<select class={field} aria-label="Status" value={f.status} onchange={(e) => edit({ status: target(e) })}>
					<option value="all">All</option>
					<option value="ready">Ready</option>
					<option value="draft">Draft</option>
				</select>
			</label>
			<label class={filterLabel}
				>Read
				<select class={field} aria-label="Read" value={f.readStatus} onchange={(e) => edit({ readStatus: target(e) })}>
					<option value="all">All</option>
					<option value="unread">Unread</option>
					<option value="read">Read</option>
				</select>
			</label>
			<label class={filterLabel}
				>Conflicts
				<select class={field} aria-label="Conflicts" value={f.merge} onchange={(e) => edit({ merge: target(e) })}>
					<option value="all">Any</option>
					<option value="conflicts">Has conflicts</option>
				</select>
			</label>
			<label class={filterLabel}
				>Target branch
				<input class="{field} w-28" aria-label="Target branch" value={f.targetBranch} placeholder="release/*" onchange={(e) => edit({ targetBranch: target(e) })} />
			</label>
			<label class={filterLabel}
				>Updated within
				<select class={field} aria-label="Updated within" value={String(f.updatedWithin)} onchange={(e) => edit({ updatedWithin: Number(target(e)) })}>
					{#each within as d (d)}<option value={String(d)}>{d ? `${d} days` : 'Any time'}</option>{/each}
				</select>
			</label>
			<label class={filterLabel}
				>Created within
				<select class={field} aria-label="Created within" value={String(f.createdWithin)} onchange={(e) => edit({ createdWithin: Number(target(e)) })}>
					{#each within as d (d)}<option value={String(d)}>{d ? `${d} days` : 'Any time'}</option>{/each}
				</select>
			</label>
			<label class={filterLabel}><input type="checkbox" checked={f.starredOnly} onchange={(e) => edit({ starredOnly: e.currentTarget.checked })} /> Starred only</label>
			<label class={filterLabel}
				>Sort
				<select class={field} aria-label="Sort" value={f.sort?.key} onchange={(e) => edit({ sort: { ...f.sort!, key: target(e) } })}>
					<option value="priority">Priority</option>
					<option value="updated">Updated</option>
					<option value="created">Created</option>
					<option value="size">Size</option>
					<option value="status">Review status</option>
					<option value="author">Author</option>
					<option value="repo">Repository</option>
					<option value="title">Title</option>
				</select>
				<select class={field} aria-label="Direction" value={f.sort?.direction} onchange={(e) => edit({ sort: { ...f.sort!, direction: target(e) } })}>
					<option value="asc">Ascending</option>
					<option value="desc">Descending</option>
				</select>
			</label>
			<label class={filterLabel}
				><input type="checkbox" checked={f.sort?.starredFirst} onchange={(e) => edit({ sort: { ...f.sort!, starredFirst: e.currentTarget.checked } })} />
				Starred first</label
			>
			<label class={filterLabel}
				>Group
				<select class={field} aria-label="Group" value={f.groupBy || 'none'} onchange={(e) => edit({ groupBy: target(e) })}>
					<option value="none">None</option>
					<option value="action">Action</option>
					<option value="repository">Repository</option>
				</select>
			</label>
		</form>
		<p data-testid="description" class="text-[length:var(--type-caption)] text-muted-foreground">{s.description || 'All PRs'} · {rows.length} of {s.total}
			{#if f.lane}<button type="button" class="ml-2 underline" onclick={() => edit({ lane: '' })}>Clear lane</button>{/if}</p>

		<BriefingBar {s} {edit} />

		<ul class="rounded-lg border bg-card px-4">
			{#each rows as { row, starred }, i (row.member?.url)}
				{#if row.groupKey && row.groupKey !== rows[i - 1]?.row.groupKey}
					{@const g = s.groups.find((x) => x.key === row.groupKey)}
					<li class="border-b pt-4 pb-1"><h2 class="text-[length:var(--type-control)] font-semibold text-muted-foreground">{g?.label} ({g?.count})</h2></li>
				{/if}
				<QueueRowView {row} {starred} login={s.login} />
			{:else}
				<li class="py-6 text-center text-muted-foreground">{s.sync?.status === 'checking' ? 'Loading…' : 'No PRs match.'}</li>
			{/each}
		</ul>

		<details class="rounded-lg border bg-card px-4 py-2">
			<summary class="cursor-pointer text-[length:var(--type-control)] font-medium">Snoozed ({s.snoozed.length})</summary>
			<ul data-testid="snoozed" class="mt-2 flex flex-col gap-2 text-[length:var(--type-control)]">
				{#each s.snoozed as p (p.member?.url)}
					<li class="flex items-center gap-2">
						<a href={resolve('/pr/[owner]/[repo]/[index]', prParams(p.member?.repo ?? '', p.member?.number ?? 0))}>{p.member?.title}</a> #{p.member?.number} · {p.wakes}
						<button
							type="button"
							class="{ghost} ml-auto"
							onclick={() =>
								act({ url: p.member!.url, field: 'snoozed', value: false }, () => queue.unsnooze({ urls: [p.member!.url] }))}
							>Unsnooze</button
						>
					</li>
				{/each}
			</ul>
		</details>
		<details class="rounded-lg border bg-card px-4 py-2">
			<summary class="cursor-pointer text-[length:var(--type-control)] font-medium">Muted ({s.muted.length})</summary>
			<ul data-testid="muted" class="mt-2 flex flex-col gap-2 text-[length:var(--type-control)]">
				{#each s.muted as p (p.member?.url)}
					<li class="flex items-center gap-2">
						<a href={resolve('/pr/[owner]/[repo]/[index]', prParams(p.member?.repo ?? '', p.member?.number ?? 0))}>{p.member?.title}</a> #{p.member?.number}
						<button
							type="button"
							class="{ghost} ml-auto"
							onclick={() =>
								act({ url: p.member!.url, field: 'muted', value: false }, () => queue.setMuted({ urls: [p.member!.url], muted: false }))}
							>Unmute</button
						>
					</li>
				{/each}
			</ul>
		</details>
	{/if}
</main>
