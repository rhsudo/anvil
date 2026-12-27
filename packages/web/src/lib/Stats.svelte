<!--
	A record's stats (issue 65c23407): a bar split by the time in each state, each state's total, lead and cycle time,
	and the timeline of stretches on request. Computed in Rust (anvil_core::stats) and kept locally. `compact` is a
	stage bar: the bar and the totals only. A total of 0 (a final state, which is a point in time) is left out.
-->
<script lang="ts">
	import { link, toneText, type Tone } from '@anvil/design-system';
	import type { Stats } from '../client/anvil/v1/issue_pb.ts';
	import { spent } from './duration.ts';

	let {
		stats,
		tones,
		words,
		compact = false,
		phone = false,
	}: {
		stats: Stats;
		tones: Record<string, Tone>;
		words: Record<string, string>;
		compact?: boolean;
		/** On the phone: what is tapped is 44 px, and it lines up with the page. */
		phone?: boolean;
	} = $props();

	let timeline = $state(false);
	const totals = $derived(stats.totals.filter((t) => t.ms > 0n));
	const total = $derived(totals.reduce((n, t) => n + Number(t.ms), 0));
	const word = (state: string) => words[state] ?? state;
	const swatch = (state: string) => `${toneText(tones[state] ?? 'muted')} bg-current`;
	const when = (ms: bigint) => new Date(Number(ms)).toLocaleString();
	const label = 'text-[12px] text-muted-foreground';
</script>

{#snippet bar()}
	{#if total > 0}
		<div class="mt-2.5 flex h-2 gap-0.5 overflow-hidden rounded-full" role="img" aria-label="Time in each state">
			{#each totals as t (t.state)}
				<span class="{swatch(t.state)} min-w-1" style:flex-grow={Number(t.ms)}></span>
			{/each}
		</div>
	{/if}
{/snippet}

{#snippet each()}
	{#each totals as t (t.state)}
		<span class="flex items-center gap-1.5 {label}" data-testid="stats-total"
			><span class="{swatch(t.state)} size-2 rounded-sm" aria-hidden="true"></span>{word(t.state)}
			<b class="font-semibold text-foreground">{spent(Number(t.ms))}</b></span
		>
	{/each}
{/snippet}

{#if compact}
	<div data-testid="stage-bar">
		{@render bar()}
		<div class="mt-2 flex flex-wrap items-center gap-x-4 gap-y-1">{@render each()}</div>
	</div>
{:else}
	<details open class="group/stats {phone ? 'px-4 py-1' : 'px-6 py-3'}" data-testid="stats">
		<summary class="flex cursor-pointer list-none items-center gap-2 font-sans text-[12px] text-muted-foreground {phone ? 'min-h-11' : ''}">
			<span class="transition-transform group-open/stats:rotate-90" aria-hidden="true">›</span>Stats
			<button type="button" class="{link} ml-auto normal-case tracking-normal {phone ? 'min-h-11 min-w-11' : ''}" aria-pressed={timeline} onclick={(e) => (e.preventDefault(), (timeline = !timeline))}>Timeline</button>
		</summary>
		{@render bar()}
		<div class="mt-2 flex flex-wrap items-center gap-x-4 gap-y-1">
			{@render each()}
			<span class="ml-auto flex gap-4 {label}">
				{#if stats.leadMs}<span data-testid="stats-lead" title="From the first state to the last">Lead time <b class="font-semibold text-foreground">{spent(Number(stats.leadMs))}</b></span>{/if}
				{#if stats.cycleMs}<span data-testid="stats-cycle" title="From the first working state to the last">Cycle time <b class="font-semibold text-foreground">{spent(Number(stats.cycleMs))}</b></span>{/if}
			</span>
		</div>
		{#if timeline}
			<ol class="m-0 mt-2.5 list-none pl-0" aria-label="Stats timeline">
				{#each stats.timeline as s, n (n)}
					<li class="flex items-center gap-2 {label}">
						<span class="{swatch(s.state)} size-2 rounded-sm" aria-hidden="true"></span>
						<span class="w-28 text-foreground">{word(s.state)}</span>
						<span>{when(s.startedMs)}</span>
						<span>→ {s.endedMs ? when(s.endedMs) : 'now'}</span>
					</li>
				{/each}
			</ol>
		{/if}
	</details>
{/if}
