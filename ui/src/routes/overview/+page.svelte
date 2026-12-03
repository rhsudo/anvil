<script lang="ts">
	import { onMount } from 'svelte';
	import { goto } from '$app/navigation';
	import { resolve } from '$app/paths';
	import { ConnectError } from '@connectrpc/connect';
	import { queue } from '#lib/api.ts';
	import { failures, hidden, store, watchQueue } from '#lib/queue.svelte.ts';
	import { tones } from '#lib/ui.ts';
	import SyncLine from '#lib/SyncLine.svelte';
	import SnoozeMenu from '#lib/SnoozeMenu.svelte';
	import QuickMerge from '#lib/QuickMerge.svelte';
	import { prParams } from '#lib/links.ts';
	import type { OverviewLane, OverviewRow } from '../../client/anvil/v1/queue_pb.ts';

	// The lanes page from the donor before it became the "morning" page (docs/parity.md). The server builds every lane.
	const LIMIT = 5;

	onMount(() => {
		const abort = new AbortController();
		void watchQueue(abort.signal);
		return () => abort.abort();
	});

	const s = $derived(store.snapshot);
	const o = $derived(s?.overview);
	const rowsOf = (lane: OverviewLane) => lane.rows.filter((r) => !hidden(r.member?.url ?? ''));
	const action = $derived((o?.lanes ?? []).filter((l) => l.id !== 'waiting'));
	const waiting = $derived(o?.lanes.find((l) => l.id === 'waiting'));
	const allClear = $derived(action.every((l) => rowsOf(l).length === 0));
	// Open by default, so the reader's own PRs show (the donor starts it collapsed); a collapse is kept in the browser.
	const WAITING_KEY = 'anvil-overview-waiting';
	let waitingOpen = $state(localStorage.getItem(WAITING_KEY) !== 'closed');
	const setWaiting = (open: boolean) => {
		waitingOpen = open;
		localStorage.setItem(WAITING_KEY, open ? 'open' : 'closed');
	};
	let error = $state('');

	const reasonTone: Record<string, string> = { ...tones, review: 'text-violet-700 dark:text-violet-400' };
	const alert = 'rounded-md border border-destructive/40 bg-destructive/10 px-3 py-2 text-destructive';

	async function run(call: () => Promise<unknown>) {
		try {
			await call();
			error = '';
		} catch (e) {
			error = ConnectError.from(e).rawMessage;
		}
	}

	// "Show all": the queue, filtered to this lane's PRs.
	async function showLane(lane: string) {
		const f = s?.filters;
		if (!f) return;
		await run(() => queue.editViewFilters({ filters: { ...f, lane } }));
		await goto(resolve('/queue'));
	}

	function jump(lane: string) {
		if (lane === 'waiting') setWaiting(true);
		document.getElementById(`lane-${lane}`)?.scrollIntoView({ block: 'start' });
	}
</script>

{#snippet row(r: OverviewRow, ready = false)}
	{@const m = r.member!}
	<li class="flex items-start gap-3 border-b py-3 last:border-b-0" data-testid="overview-row" data-url={m.url}>
		<div class="min-w-0 flex-1">
			<a href={resolve('/pr/[owner]/[repo]/[index]', prParams(m.repo, m.number))} class="font-medium hover:underline" aria-label={r.description || undefined}>{r.title || m.title}</a>
			<div class="mt-0.5 flex flex-wrap items-center gap-x-2 text-[length:var(--type-caption)] text-muted-foreground">
				{#each r.reasons as reason (reason.id)}
					<span class="font-medium {reasonTone[reason.tone] ?? ''}">{reason.label}</span>
				{/each}
				{#each r.mergeNotes as note (note.kind)}<span>{note.text}</span>{/each}
				<span>{m.repo}</span>
				<span>#{m.number}</span>
				{#if r.person}<span>{r.person}</span>{/if}
				<!-- eslint-disable-next-line svelte/no-navigation-without-resolve -- the failing job on Forgejo, not an app route -->
				{#if r.link}<a href={r.link} target="_blank" rel="noreferrer" class="hover:text-foreground hover:underline">Open the failing job ↗</a>{/if}
			</div>
		</div>
		<span
			class="flex shrink-0 items-center gap-1.5 text-[length:var(--type-caption)] {r.stale ? 'text-amber-600 dark:text-amber-400' : 'text-muted-foreground'}"
			title="Waiting {r.sinceLabel}, {new Date(Number(r.since)).toLocaleString()}"
		>
			<time datetime={new Date(Number(r.since)).toISOString()}>{r.waiting}</time>
			{#if r.stale}<span class="rounded-full border border-current px-1.5" title={r.staleTitle}>{r.staleLabel}</span>{/if}
		</span>
		<!-- A base-branch row (its own title) is about the branch, not the merged PR: nothing to snooze. -->
		{#if ready && !r.title}<QuickMerge member={m} />{/if}
		{#if !r.title}<SnoozeMenu member={m} login={s?.login ?? ''} />{/if}
	</li>
{/snippet}

{#snippet lane(l: OverviewLane, collapsed = false, toggle?: () => void)}
	{@const rows = rowsOf(l)}
	<section id="lane-{l.id}" data-testid="lane" data-lane={l.id} aria-labelledby="lane-{l.id}-heading" class="flex flex-col gap-1">
		<div class="flex items-baseline gap-3">
			<h2 id="lane-{l.id}-heading" class="text-[length:var(--type-section-title)] font-semibold">
				{#if toggle && rows.length}
					<button type="button" aria-expanded={!collapsed} onclick={toggle}>{collapsed ? '▸' : '▾'} {l.label}</button>
				{:else}{l.label}{/if}
			</h2>
			{#if rows.length}
				<button
					type="button"
					class="rounded-full bg-secondary px-2 text-[length:var(--type-caption)] font-medium hover:bg-accent"
					aria-label="{l.label}: open all {rows.length} in the queue"
					onclick={() => showLane(l.id)}>{rows.length}</button
				>
				{#if l.summary}<span class="text-[length:var(--type-caption)] text-muted-foreground">{l.summary}</span>{/if}
			{:else}
				<span class="text-[length:var(--type-caption)] text-muted-foreground">{l.empty}</span>
			{/if}
		</div>
		{#if rows.length && !collapsed}
			<ul class="rounded-lg border bg-card px-4">
				{#each rows.slice(0, LIMIT) as r (r.id)}{@render row(r, l.id === 'merge')}{/each}
			</ul>
			{#if rows.length > LIMIT}
				<button type="button" class="self-start text-[length:var(--type-control)] text-muted-foreground hover:text-foreground" onclick={() => showLane(l.id)}
					>Show all {rows.length} →</button
				>
			{/if}
		{/if}
		{#if l.parked.length && !collapsed}
			<details class="mt-1">
				<summary class="cursor-pointer text-[length:var(--type-caption)] text-muted-foreground">Parked ({l.parked.length})</summary>
				<ul class="mt-1 rounded-lg border bg-card px-4">
					{#each l.parked as r (r.id)}{@render row(r)}{/each}
				</ul>
			</details>
		{/if}
	</section>
{/snippet}

<main class="flex flex-col gap-6">
	<div class="flex items-baseline justify-between gap-4">
		<div>
			<h1 class="text-[length:var(--type-page-title)] font-semibold">Overview</h1>
			<p class="text-[length:var(--type-control)] text-muted-foreground">What you can act on now, across your repositories.</p>
		</div>
		<SyncLine snapshot={s} onrefresh={() => run(() => queue.refresh({}))} />
	</div>
	{#if store.streamError}<p role="alert" class={alert}>Updates stopped: {store.streamError}. Retrying…</p>{/if}
	{#if error}<p role="alert" class={alert}>{error}</p>{/if}
	{#each failures() as p (p.id)}<p role="alert" class={alert}>{p.error}</p>{/each}

	{#if s && !s.login}
		<p class="text-muted-foreground"><a class="underline" href={resolve('/')}>Sign in to Forgejo</a> to see your PRs.</p>
	{:else if o && s?.sync?.checkedAt}
		{#if o.briefing}<p data-testid="briefing" class="text-[length:var(--type-body)]">{o.briefing}</p>{/if}
		<nav aria-label="Lanes" class="flex flex-wrap items-center gap-2 text-[length:var(--type-control)]">
			{#each o.lanes as l, i (l.id)}
				{#if i > 0}<span aria-hidden="true" class="text-muted-foreground">·</span>{/if}
				<button
					type="button"
					class="flex gap-1.5 rounded-md px-1.5 py-0.5 hover:bg-accent {rowsOf(l).length ? '' : 'text-muted-foreground'}"
					aria-label="{l.label}: {rowsOf(l).length}. Go to the lane."
					onclick={() => jump(l.id)}><span>{l.countLabel}</span><span class="font-semibold tabular">{rowsOf(l).length}</span></button
				>
			{/each}
		</nav>
		{#if allClear}
			<p role="status" class="rounded-lg border bg-card px-4 py-6 text-center text-muted-foreground">All clear. Nothing needs you right now.</p>
		{:else}
			{#each action as l (l.id)}{@render lane(l)}{/each}
		{/if}
		{#if waiting}{@render lane(waiting, !waitingOpen, () => setWaiting(!waitingOpen))}{/if}
		{#if o.unchecked > 0}
			<p class="text-[length:var(--type-caption)] text-muted-foreground">
				Status not checked yet for {o.unchecked} of your PRs. They join a lane when Forgejo reports it.
			</p>
		{/if}
	{:else if s}
		<!-- Before the first sync the lanes are empty, which is not the same as all clear. -->
		<p class="text-muted-foreground">{s.sync?.message || 'Loading…'}</p>
	{/if}
</main>
