<script lang="ts">
	import { onMount } from 'svelte';
	import { goto } from '$app/navigation';
	import { resolve } from '$app/paths';
	import { ConnectError } from '@connectrpc/connect';
	import { OverviewLanes, Toolbar, Banner, type LaneData } from '@anvil/design-system';
	import { queue } from '#lib/api.ts';
	import { failures, hidden, store, watchQueue } from '#lib/queue.svelte.ts';
	import SyncLine from '#lib/SyncLine.svelte';
	import SnoozeMenu from '#lib/SnoozeMenu.svelte';
	import QuickMerge from '#lib/QuickMerge.svelte';
	import { prParams } from '#lib/links.ts';
	import { overviewRow } from '#lib/overviewRows.ts';
	import type { OverviewLane, OverviewRow } from '../../client/anvil/v1/queue_pb.ts';

	// The lanes page from the donor before it became the "morning" page (docs/parity.md). The server builds every lane.
	onMount(() => {
		const abort = new AbortController();
		void watchQueue(abort.signal);
		return () => abort.abort();
	});

	const s = $derived(store.snapshot);
	const o = $derived(s?.overview);
	const row = (r: OverviewRow) => overviewRow(r, resolve('/pr/[owner]/[repo]/[index]', prParams(r.member?.repo ?? '', r.member?.number ?? 0)));
	type Row = ReturnType<typeof row>;
	// A snoozed or muted row leaves at once, before the server's next snapshot says so.
	const lane = (l: OverviewLane): LaneData<Row> => ({
		id: l.id,
		label: l.label,
		short: l.countLabel,
		empty: l.empty,
		summary: l.summary || undefined,
		rows: l.rows.filter((r) => !hidden(r.member?.url ?? '')).map(row),
		parked: l.parked.filter((r) => !hidden(r.member?.url ?? '')).map(row)
	});
	const lanes = $derived((o?.lanes ?? []).map(lane));
	const action = $derived(lanes.filter((l) => l.id !== 'waiting'));
	const waiting = $derived(lanes.find((l) => l.id === 'waiting'));
	// Open by default, so the reader's own PRs show (the donor starts it collapsed); a collapse is kept in the browser.
	const WAITING_KEY = 'anvil-overview-waiting';
	let waitingOpen = $state(localStorage.getItem(WAITING_KEY) !== 'closed');
	const setWaiting = (open: boolean) => {
		waitingOpen = open;
		localStorage.setItem(WAITING_KEY, open ? 'open' : 'closed');
	};
	let error = $state('');

	async function run(call: () => Promise<unknown>) {
		try {
			await call();
			error = '';
		} catch (e) {
			error = ConnectError.from(e).rawMessage;
		}
	}

	// A lane's count: the queue, filtered to this lane's PRs.
	async function showLane(id: string) {
		const f = s?.filters;
		if (!f) return;
		await run(() => queue.editViewFilters({ filters: { ...f, lane: id } }));
		await goto(resolve('/queue'));
	}

	function jump(id: string) {
		if (id === 'waiting') setWaiting(true);
		document.getElementById(`lane-${id}`)?.scrollIntoView({ block: 'start' });
	}
</script>

<div class="grid h-full min-h-0 grid-rows-[auto_auto_minmax(0,1fr)]">
	<Toolbar title="Overview" sub="What you can act on now">
		{#if o && s?.sync?.checkedAt}
			<nav aria-label="Lanes" class="flex items-center gap-0.5 font-sans text-[12px]">
				{#each lanes as l (l.id)}
					<button
						type="button"
						class="flex gap-1.5 rounded-[var(--ds-radius)] px-1.5 py-0.5 hover:bg-muted {l.rows.length ? 'text-foreground' : 'text-muted-foreground'}"
						aria-label="{l.label}: {l.rows.length}. Go to the lane."
						onclick={() => jump(l.id)}><span>{l.short}</span><span class="font-mono font-semibold">{l.rows.length}</span></button
					>
				{/each}
			</nav>
		{/if}
		<SyncLine snapshot={s} onrefresh={() => run(() => queue.refresh({}))} />
	</Toolbar>
	<div>
		{#if store.streamError}<Banner tone="danger" icon="alert">Updates stopped: {store.streamError}. Retrying…</Banner>{/if}
		{#if error}<Banner tone="danger" icon="alert">{error}</Banner>{/if}
		{#each failures() as p (p.id)}<Banner tone="danger" icon="alert">{p.error}</Banner>{/each}
	</div>

	{#if s && !s.login}
		<p class="px-3 py-4 text-muted-foreground"><a class="underline" href={resolve('/')}>Sign in to Forgejo</a> to see your PRs.</p>
	{:else if o && s?.sync?.checkedAt}
		<OverviewLanes
			lanes={action}
			{waiting}
			{waitingOpen}
			onToggleWaiting={() => setWaiting(!waitingOpen)}
			onQueue={showLane}
			allClear={action.every((l) => l.rows.length === 0)}
			summary={o.briefing || undefined}
			footnote={o.unchecked > 0 ? `Status not checked yet for ${o.unchecked} of your PRs. They join a lane when Forgejo reports it.` : undefined}
		>
			{#snippet actions(r: Row)}
				{#if r.source.canMerge && r.source.member}<QuickMerge member={r.source.member} />{/if}
				<!-- A base-branch row (its own title) is about the branch, not the merged PR: nothing to snooze. -->
				{#if !r.source.title && r.source.member}<SnoozeMenu member={r.source.member} login={s?.login ?? ''} />{/if}
			{/snippet}
		</OverviewLanes>
	{:else if s}
		<!-- Before the first sync the lanes are empty, which is not the same as all clear. -->
		<p class="px-3 py-4 text-muted-foreground">{s.sync?.message || 'Loading…'}</p>
	{/if}
</div>
