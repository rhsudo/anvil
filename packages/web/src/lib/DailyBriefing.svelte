<!--
	The briefing: what Brief all last wrote across the queue's briefed PRs, on the Overview. Plain text: model output
	is never rendered as Markdown. Each item links to its PR.
-->
<script lang="ts">
	import { resolve } from '$app/paths';
	import { btn, PaneTitle } from '@anvil/design-system';
	import { ConnectError } from '@connectrpc/connect';
	import { queue } from './api.ts';
	import { prParams } from './links.ts';
	import { onMount } from 'svelte';
	import AdapterHint from './AdapterHint.svelte';
	import { ai, aiOff, loadAi } from './ai.svelte.ts';
	import type { DailyBriefing } from '../client/anvil/v1/queue_pb.ts';

	let { daily, canRun, running, runError }: { daily: DailyBriefing; canRun: boolean; running: boolean; runError: string } = $props();

	// Regenerate is Brief all: it briefs the queue's PRs that are missing or out of date, then writes this again. Only
	// when asked (invariant 6); its progress and Cancel show on Pull requests.
	let error = $state('');
	onMount(() => void loadAi());
	async function regenerate() {
		try {
			await queue.briefAll({});
			error = '';
		} catch (e) {
			error = ConnectError.from(e).rawMessage;
		}
	}

	const time = (ms: bigint) => new Date(Number(ms)).toLocaleTimeString([], { hour: 'numeric', minute: '2-digit' });
	/** "owner/name#12" to the PR page; undefined when the label is not one. */
	function href(pr: string) {
		const m = /^(.+)#(\d+)$/.exec(pr);
		return m ? resolve('/pr/[owner]/[repo]/[index]', prParams(m[1], Number(m[2]))) : undefined;
	}
</script>

<section aria-label="Briefing" data-testid="daily-briefing" class="border-b border-border">
	<!-- 36px, as the Files and Diff titles, so the button clears the title's lines. -->
	<div class="contents [&>*]:h-9">
	<PaneTitle title="Briefing">
		{#if !aiOff()}<button type="button" class={btn()} disabled={!canRun || running} title={canRun ? undefined : 'No PRs on Pull requests to brief'} onclick={regenerate}
			>{running ? 'Writing…' : 'Regenerate'}</button
		>{/if}
	</PaneTitle>
	</div>
	{#if aiOff()}<AdapterHint text="Briefings are off: no model is set up." section="ai" caption={ai.unavailable} />{/if}
	{#if error || runError}<p role="alert" class="m-0 px-3 pt-2 text-[length:var(--type-caption)] text-[var(--ds-danger)]">{error || runError}</p>{/if}
	<div class="px-3 py-3">
		<p class="m-0 whitespace-pre-wrap text-[13.5px] leading-relaxed">{daily.summary}</p>
		{#if daily.items.length}
			<ol class="mt-2 list-decimal pl-5 text-[length:var(--type-control)] leading-relaxed">
				{#each daily.items as item (item.pr)}
					{@const to = href(item.pr)}
					<li>
						{#if to}<a class="font-medium text-[var(--ds-brand)] hover:underline" href={to}>{item.pr}</a>{:else}<span class="font-medium">{item.pr}</span>{/if}
						{item.line}
					</li>
				{/each}
			</ol>
		{/if}
		<p class="mt-2 mb-0 text-[length:var(--type-caption)] text-muted-foreground">
			Written {time(daily.writtenMs)} · {daily.prs} PR{daily.prs === 1 ? '' : 's'} · {daily.model} 
		</p>
	</div>
</section>
