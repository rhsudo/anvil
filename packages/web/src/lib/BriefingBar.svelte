<!--
	Briefings on the queue: Brief all (only when asked; it briefs what is missing or out of date, then writes the daily
	briefing, which shows on the Overview), its progress and Cancel, and the briefing chips (each sets the Briefing filter).
	Briefings are plain text: model output is never rendered as Markdown.
-->
<script lang="ts">
	import { ConnectError } from '@connectrpc/connect';
	import { queue } from './api.ts';
	import type { QueueFilters, QueueSnapshot } from '../client/anvil/v1/queue_pb.ts';
	import { btn } from '@anvil/design-system';
	import { resolve } from '$app/paths';
	import { onMount } from 'svelte';
	import AdapterHint from './AdapterHint.svelte';
	import { ai, aiOff, loadAi } from './ai.svelte.ts';

	let { s, edit }: { s: QueueSnapshot; edit: (change: Partial<QueueFilters>) => void } = $props();

	const b = $derived(s.briefings);
	const current = $derived(s.rows.find((r) => r.member?.url === b?.current)?.member);
	let error = $state('');
	onMount(() => void loadAi());

	async function call(fn: () => Promise<unknown>) {
		try {
			await fn();
			error = '';
		} catch (e) {
			error = ConnectError.from(e).rawMessage;
		}
	}

	const label = $derived(
		b?.toBrief ? `Brief ${b.toBrief} PR${b.toBrief === 1 ? '' : 's'}` : 'Write briefing'
	);
	const chips = $derived([
		{ value: 'all', label: 'All', n: undefined },
		{ value: 'ready', label: 'Ready', n: b?.ready ?? 0 },
		{ value: 'stale', label: 'Out of date', n: b?.stale ?? 0 },
		{ value: 'failed', label: 'Failed', n: b?.failed ?? 0 },
		{ value: 'none', label: 'None', n: b?.none ?? 0 }
	].filter((c) => c.value !== 'failed' || c.n));
	const chip =
		'rounded-full border px-2 py-0.5 text-[length:var(--type-caption)] text-muted-foreground hover:bg-accent aria-pressed:bg-accent aria-pressed:font-medium aria-pressed:text-foreground';
</script>

<!-- With no PRs there is nothing to brief and every count is 0: the bar stays out of the way (a run still shows). The
     counts are the whole queue's, so a chip that empties the list keeps the bar, and its chips, to go back. -->
{#if b?.ready || b?.stale || b?.failed || b?.none || b?.running || error || b?.error}
<section aria-label="Briefings" class="flex flex-col gap-2" data-testid="briefings">
	<div class="flex flex-wrap items-center gap-2">
		{#if b?.running}
			<span role="status" class="text-[length:var(--type-control)] text-muted-foreground"
				>Briefing {Math.min(b.done + 1, b.total)}/{b.total}{current ? ` · #${current.number}` : ''}…</span
			>
			<button type="button" class={btn('ghost')} onclick={() => call(() => queue.cancelBriefing({}))}>Cancel</button>
		{:else if aiOff()}
			<AdapterHint text="Briefings are off: no model is set up." section="ai" caption={ai.unavailable} />
		{:else}
			<button type="button" class={btn('primary')} disabled={!s.rows.length} onclick={() => call(() => queue.briefAll({}))}>{label}</button>
			<a class="text-[length:var(--type-caption)] text-muted-foreground hover:text-foreground hover:underline" href={resolve('/overview')}>Briefing → Overview</a>
		{/if}
		<div role="group" aria-label="Briefing" class="flex flex-wrap gap-1">
			{#each chips as c (c.value)}
				<button type="button" class={chip} aria-pressed={(s.filters?.briefing || 'all') === c.value} onclick={() => edit({ briefing: c.value })}
					>{c.label}{c.n === undefined ? '' : ` ${c.n}`}</button
				>
			{/each}
		</div>
	</div>
	{#if error || b?.error}<p role="alert" class="text-[length:var(--type-caption)] text-[var(--ds-danger)]">{error || b?.error}</p>{/if}
</section>
{/if}
