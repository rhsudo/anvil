<!-- One group of a goal on a phone: what it waits for, its pull request, times, steps, plan, notes and history. The row above
     it opens it. Its behaviour is state.svelte.ts's. -->
<script lang="ts">
	import { phone, press } from '@anvil/design-system';
	import { fences } from '#lib/diagrams/fences.ts';
	import { finishingText } from '#lib/finishing.ts';
	import { STAGE_TONES, STAGE_WORDS } from '#lib/goalStages.ts';
	import { localPr, prLabel } from '#lib/prLinks.ts';
	import { stallLabel } from '#lib/stall.ts';
	import Stats from '#lib/Stats.svelte';
	import PhoneSteps from '#lib/terminal/PhoneSteps.svelte';
	import { openSession } from '#lib/terminals.svelte.ts';
	import type { GoalGroup } from '../../client/anvil/v1/goal_pb.ts';
	import { approvedDraft, counts, deciders } from './record.ts';
	import { canBeDone, prPage, type GoalPage } from './state.svelte.ts';

	let { view, x }: { view: GoalPage; x: GoalGroup } = $props();

	const { got, busy, waitsFor } = $derived(view);
	const closed = $derived(x.state === 'closed' ? view.closedWords(x) : undefined);
	const deviations = $derived((got?.deviations ?? []).filter((d) => d.groupN === x.n));
	const history = $derived((got?.history ?? []).filter((h) => h.groupN === x.n));
	const quiet = 'text-[13px] text-muted-foreground [overflow-wrap:anywhere]';
	const warn = 'text-[14px] text-[var(--ds-warning)] [overflow-wrap:anywhere]';
	const fold = 'flex min-h-11 cursor-pointer items-center text-[14px]';
</script>

<div class="flex flex-col gap-3 border-b border-border bg-card px-4 py-3.5" role="region" aria-label="Group {x.n}">
	{#if x.stallSinceMs}<p class={warn} role="status">{stallLabel(x.stallReview, x.stallSinceMs)}</p>{/if}
	{#if x.finishing || x.reviewActive}
		<div class="flex items-center gap-3" data-testid="finish-status">
			<p class="min-w-0 flex-1 text-[14px]" role="status">{x.finishing ? finishingText(x.finishing, waitsFor) : waitsFor ? `Waiting: ${waitsFor}` : 'review running in the background…'}</p>
			<button type="button" class={phone.btn('danger', true)} disabled={busy} onclick={press(view.stopFinish)}>Stop</button>
		</div>
	{:else if x.finished && x.state === 'running'}
		<p class="text-[14px]">finish_group passed, but its close refused (the session says why): fix it, then Close.</p>
	{/if}
	{#if closed}
		{#if x.look}<p class={warn}>Before its PR merges, the goal's session looks at: {x.look}.</p>{/if}
		<p class={closed.warn ? warn : quiet} data-testid={closed.id}>{closed.text}</p>
	{:else if x.state === 'not_started' && x.locked}
		<p class={quiet}>{x.locked}</p>
	{/if}
	{#if x.largePr}<p class={warn} data-testid="group-large-pr">{x.largePr}</p>{/if}
	{#if x.prUrl || (x.state === 'running' && x.sessionId) || canBeDone(x)}
		<div class="flex flex-wrap gap-2.5">
			{#if x.state === 'running' && x.sessionId}<button type="button" class={phone.btn('primary', true)} onclick={() => openSession(x.sessionId)}>Open session</button>{/if}
			<!-- eslint-disable-next-line svelte/no-navigation-without-resolve -- prPage resolves the route -->
			{#if x.prUrl}<a class={phone.btn('default', true)} href={prPage(x.prUrl)}>{localPr(x.prUrl) ? 'Local PR' : 'PR'} {prLabel(x.prUrl)}</a>{/if}
			{#if canBeDone(x)}<button type="button" class={phone.btn('default', true)} disabled={busy} onclick={press(() => view.groupDone(x.n))}>Group done</button>{/if}
		</div>
	{/if}
	{#if x.summary}
		<details class="group/sum">
			<summary class="flex min-h-11 cursor-pointer list-none items-center text-[14px] [&::-webkit-details-marker]:hidden"><span class="line-clamp-3 text-muted-foreground group-open/sum:hidden">{x.summary}</span><span class="hidden underline group-open/sum:inline">Less</span></summary>
			<p class="text-[14px] whitespace-pre-line text-muted-foreground [overflow-wrap:anywhere]">{x.summary}</p>
		</details>
	{/if}
	{#if x.steps.length}<PhoneSteps goalId={view.id} steps={x.steps} running={x.state === 'running'} verifying={x.verifying} ontick={view.ticked} />{/if}
	{#each approvedDraft(got, x.n) as approved (approved.n)}
		<details class="border-t border-border" data-testid="approved-draft">
			<summary class={fold}>{approved.recorded ? 'Group plan' : 'Approved plan'}</summary>
			<!-- eslint-disable-next-line svelte/no-at-html-tags -- rendered and sanitized on the server (anvil_core::markdown) -->
			<div {@attach fences} class="anvil-markdown [overflow-wrap:anywhere]">{@html approved.html}</div>
		</details>
	{/each}
	{#if x.stats?.timeline.length}
		<div class="border-t border-border pt-2.5" data-testid="group-stages">
			<Stats compact stats={x.stats} tones={STAGE_TONES} words={STAGE_WORDS} />
			{#if counts(x.counts).length}<p class="mt-1 {quiet}">{counts(x.counts).join(' · ')}</p>{/if}
			{#each deciders(got, x.n, ['draft', 'verify']) as line (line)}<p class="mt-1 {quiet}">{line}</p>{/each}
		</div>
	{/if}
	{#if x.notes}<p class="text-[14px] [overflow-wrap:anywhere]">Notes: {x.notes}</p>{/if}
	{#if x.patchPath}<p class={quiet}>Unsaved work saved as {x.patchPath}</p>{/if}
	{#each deviations as d (d.createdMs)}<p class="text-[14px] [overflow-wrap:anywhere]">Deviation: {d.text}</p>{/each}
	{#if history.length}
		<details class="border-t border-border" data-testid="group-history">
			<summary class={fold}>History</summary>
			<ul class="flex flex-col gap-2 text-[14px]">
				{#each history as h, i (i)}<li class="[overflow-wrap:anywhere]"><span class="text-[13px] text-muted-foreground">{new Date(Number(h.atMs)).toLocaleString()}</span> {h.text}</li>{/each}
			</ul>
		</details>
	{/if}
</div>
