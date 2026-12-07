<!--
	Briefings on the queue: Brief all (only when asked; it briefs what is missing or out of date, then writes the daily
	briefing), its progress and Cancel, the briefing chips (each sets the Briefing filter), and the daily briefing.
	Briefings are plain text: model output is never rendered as Markdown.
-->
<script lang="ts">
	import { ConnectError } from '@connectrpc/connect';
	import { queue } from './api.ts';
	import type { QueueFilters, QueueSnapshot } from '../client/anvil/v1/queue_pb.ts';
	import { btn } from '@anvil/design-system';

	let { s, edit }: { s: QueueSnapshot; edit: (change: Partial<QueueFilters>) => void } = $props();

	const b = $derived(s.briefings);
	const daily = $derived(s.daily);
	const current = $derived(s.rows.find((r) => r.member?.url === b?.current)?.member);
	let error = $state('');

	async function call(fn: () => Promise<unknown>) {
		try {
			await fn();
			error = '';
		} catch (e) {
			error = ConnectError.from(e).rawMessage;
		}
	}

	const label = $derived(
		b?.toBrief ? `Brief ${b.toBrief} PR${b.toBrief === 1 ? '' : 's'}` : 'Daily briefing only'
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
	const time = (ms: bigint) => new Date(Number(ms)).toLocaleTimeString([], { hour: 'numeric', minute: '2-digit' });
</script>

<section aria-label="Briefings" class="flex flex-col gap-2" data-testid="briefings">
	<div class="flex flex-wrap items-center gap-2">
		{#if b?.running}
			<span role="status" class="text-[length:var(--type-control)] text-muted-foreground"
				>Briefing {Math.min(b.done + 1, b.total)}/{b.total}{current ? ` · #${current.number}` : ''}…</span
			>
			<button type="button" class={btn('ghost')} onclick={() => call(() => queue.cancelBriefing({}))}>Cancel</button>
		{:else}
			<button type="button" class={btn('primary')} disabled={!s.rows.length} onclick={() => call(() => queue.briefAll({}))}>{label}</button>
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
	{#if daily}
		<article class="rounded-lg border bg-card p-3" data-testid="daily-briefing">
			<h2 class="text-[length:var(--type-control)] font-semibold">Daily briefing</h2>
			<p class="mt-1 whitespace-pre-wrap">{daily.summary}</p>
			{#if daily.items.length}
				<ol class="mt-2 list-decimal pl-5 text-[length:var(--type-control)]">
					{#each daily.items as item (item.pr)}
						<li>
							<button
								type="button"
								class="font-medium hover:underline"
								onclick={() => document.querySelector(`[data-url="${CSS.escape(item.url)}"]`)?.scrollIntoView({ block: 'center' })}
								>{item.pr}</button
							>
							{item.line}
						</li>
					{/each}
				</ol>
			{/if}
			<p class="mt-2 text-[length:var(--type-caption)] text-muted-foreground">
				Written {time(daily.writtenMs)} · {daily.prs} PR{daily.prs === 1 ? '' : 's'} · {daily.model}
			</p>
		</article>
	{/if}
</section>
