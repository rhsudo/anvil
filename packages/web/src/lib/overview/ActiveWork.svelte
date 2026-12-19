<script lang="ts">
	// Active work in three columns: Now (each running goal), Next (each repository's next queued items) and Priorities
	// (urgent and high issues not yet queued). The server chose and ordered them; this only shows them.
	import { resolve } from '$app/paths';
	import { PaneTitle, ProgressBar, toneText } from '@anvil/design-system';
	import { DashboardPriority, type DashboardIssue, type DashboardNow } from '../../client/anvil/v1/overview_pb.ts';
	import type { WorkRepository } from '../../client/anvil/v1/work_pb.ts';
	import { agentLabel } from '../agents.ts';
	import { folderName, showInDock } from '../terminals.svelte.ts';
	import { issueStateTone, nowCard, prCiWord } from '../overview.ts';

	let {
		now,
		next,
		priorities,
		nowMs
	}: { now: DashboardNow[]; next: WorkRepository[]; priorities: DashboardIssue[]; nowMs: number } = $props();

	const PRIORITIES = 5;
	let all = $state(false);
	const shown = $derived(all ? priorities : priorities.slice(0, PRIORITIES));
	const card = 'overflow-hidden rounded-lg border border-[var(--ds-line)] bg-card';
	const empty = 'px-3 py-2 font-sans text-[12px] text-muted-foreground';
	const goalHref = (id: string) => `${resolve('/local/goal')}?${new URLSearchParams({ id })}`;
	const issueHref = (id: string) => `${resolve('/local/issue')}?${new URLSearchParams({ id })}`;
</script>

<div class="grid gap-3 lg:grid-cols-3">
	<section class={card} aria-label="Now">
		<PaneTitle title="Now" count={now.length} />
		<ul class="m-0 flex list-none flex-col gap-2 p-3">
			{#each now as g (g.goalId)}
				{@const c = nowCard(g, nowMs)}
				<li class="flex flex-col gap-1.5 font-sans text-[12.5px]" data-testid="now-card">
					<!-- eslint-disable-next-line svelte/no-navigation-without-resolve -- goalHref() resolves the route; only the query differs -->
					<a class="truncate font-medium text-foreground hover:underline" href={goalHref(g.goalId)}>{g.title}</a>
					<span class="text-muted-foreground">{folderName(g.repo)} · {c.group}{g.oneShot ? ' · one-shot' : ''}</span>
					<ProgressBar value={c.progress} label="{g.stepsDone} of {g.stepsTotal} steps" />
					<span class="flex flex-wrap gap-x-2 text-[12px] text-muted-foreground">
						<span>{g.stepsDone} of {g.stepsTotal} steps</span>
						{#if g.sessionId}
							<button type="button" class="underline hover:text-foreground" onclick={() => showInDock(g.sessionId)}
								>Session{c.running ? `, ${c.running}` : ''}</button
							>
						{/if}
						{#if g.waits}<span class={toneText('warn')}>Waits: {g.waits}</span>{/if}
						{#if prCiWord(g.prCi)}<span class={toneText(prCiWord(g.prCi) === 'CI failed' ? 'danger' : 'ok')}>{prCiWord(g.prCi)}</span>{/if}
					</span>
				</li>
			{:else}
				<li class={empty}>No goal is running.</li>
			{/each}
		</ul>
	</section>
	<section class={card} aria-label="Next">
		<PaneTitle title="Next" />
		<div class="flex flex-col gap-3 p-3 font-sans text-[12.5px]">
			{#each next as r (r.cwd)}
				<div class="flex flex-col gap-1" data-testid="next-repo">
					<span class="flex justify-between text-muted-foreground"
						><span class="font-medium text-foreground">{r.name || folderName(r.cwd)}</span><span
							>{r.openPrs} of {r.prLimit} open PRs</span
						></span
					>
					<ol class="m-0 list-decimal pl-5">
						{#each r.items as i (i.issueId || i.goalId)}
							<li class="truncate">
								{#if i.issueId}
									<!-- eslint-disable-next-line svelte/no-navigation-without-resolve -- issueHref() resolves the route -->
									<a class="hover:underline" href={issueHref(i.issueId)}>{i.title}</a>
								{:else}{i.title}{/if}
								<span class="text-muted-foreground"> · {i.agent ? agentLabel(i.agent) : 'the pool picks'}</span>
							</li>
						{:else}
							<li class="list-none text-muted-foreground">Nothing queued.</li>
						{/each}
					</ol>
				</div>
			{:else}
				<p class={empty}>Nothing queued.</p>
			{/each}
		</div>
	</section>
	<section class={card} aria-label="Priorities">
		<PaneTitle title="Priorities" count={priorities.length} />
		<ul class="m-0 list-none p-0">
			{#each shown as i (i.id)}
				{@const st = issueStateTone(i.state)}
				<li data-testid="priority">
					<!-- eslint-disable-next-line svelte/no-navigation-without-resolve -- issueHref() resolves the route -->
					<a class="flex h-8 min-w-0 items-center gap-2 px-3 font-sans text-[12.5px] hover:bg-muted" href={issueHref(i.id)}>
						<span class="w-14 flex-none {toneText(i.priority === DashboardPriority.URGENT ? 'danger' : 'warn')}">{i.priority === DashboardPriority.URGENT ? 'Urgent' : 'High'}</span>
						{#if i.key}<span class="flex-none font-mono text-muted-foreground">{i.key}</span>{/if}
						<span class="min-w-0 flex-1 truncate">{i.title}</span>
						<span class="sr-only">{st.word}</span>
					</a>
				</li>
			{:else}
				<li class={empty}>No urgent or high issue waits.</li>
			{/each}
		</ul>
		{#if priorities.length > PRIORITIES}
			<button type="button" class="w-full px-3 py-2 text-left font-sans text-[12px] text-muted-foreground hover:bg-muted" onclick={() => (all = !all)}
				>{all ? 'Show fewer' : `Show all ${priorities.length}`}</button
			>
		{/if}
	</section>
</div>
