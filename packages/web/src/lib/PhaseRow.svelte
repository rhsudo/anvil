<!--
	Where a goal is: one card per phase, equal widths, the current one's line bold and led to what it is about. The server
	decides every state and word (crates/core/src/local/phase.rs); goal_status says the same ones. Narrow, the row scrolls
	sideways and brings the current card into view.
-->
<script lang="ts">
	import { resolve } from '$app/paths';
	import { prParams } from '#lib/links.ts';
	import { goalPrHref } from '#lib/prLinks.ts';
	import { openSession } from '#lib/terminals.svelte.ts';
	import { GoalPhaseState as S, type GoalPhase } from '../client/anvil/v1/goal_pb.ts';

	let { phases, phone = false }: { phases: GoalPhase[]; /** On the phone: what is tapped is 44 px. */ phone?: boolean } = $props();

	const BAR: Record<S, string> = {
		[S.UNSPECIFIED]: 'bg-border',
		[S.DONE]: 'bg-[var(--ds-success)]',
		[S.CURRENT]: 'bg-[var(--ds-brand)]',
		[S.YOUR_TURN]: 'bg-[var(--ds-warning)]',
		[S.STOPPED]: 'bg-[var(--ds-danger)]',
		[S.TO_COME]: 'bg-border'
	};
	let row = $state<HTMLElement>();
	const at = $derived(phases.findIndex((p) => p.current));
	$effect(() => {
		const li = row?.children[at] as HTMLElement | undefined;
		// Not scrollIntoView: it would move the page too.
		if (row && li) row.scrollLeft = li.offsetLeft - (row.clientWidth - li.offsetWidth) / 2;
	});
	const prHref = (url: string) =>
		goalPrHref(url, (repo, n) => resolve('/pr/[owner]/[repo]/[index]', prParams(repo, n)), resolve('/local/pr'));
</script>

<ol bind:this={row} aria-label="Phases" data-testid="phase-row" class="relative m-0 flex list-none gap-1 overflow-x-auto p-0 pb-1">
	{#each phases as p, i (p.kind)}
		{@const lit = p.state === S.CURRENT || p.state === S.YOUR_TURN || (p.current && p.state === S.STOPPED)}
		{@const line = `text-left text-[12.5px] leading-snug [overflow-wrap:anywhere] ${lit ? 'font-semibold text-foreground' : 'text-muted-foreground'} ${phone && (p.prUrl || p.threadId || p.sessionId) ? 'inline-block min-h-11 min-w-11' : ''}`}
		<li
			aria-current={p.current ? 'step' : undefined}
			data-testid="phase"
			data-state={S[p.state].toLowerCase()}
			class="flex min-w-[124px] flex-1 basis-0 flex-col gap-1.5 {lit ? 'bg-card' : ''}"
		>
			<span class="h-1 {BAR[p.state]}"></span>
			<span class="px-2 text-[11px] font-medium tracking-[.06em] uppercase {lit ? 'text-foreground' : 'text-muted-foreground'}">{i + 1} {p.name}</span>
			<span class="px-2 pb-2">
				{#if p.prUrl}
					<!-- eslint-disable-next-line svelte/no-navigation-without-resolve -- prHref resolves the route -->
					<a class="{line} underline" href={prHref(p.prUrl)}>{p.line}</a>
				{:else if p.threadId}
					<a class="{line} underline" href="{resolve('/inbox')}?thread={encodeURIComponent(p.threadId)}">{p.line}</a>
				{:else if p.sessionId}
					<button type="button" class="{line} cursor-pointer underline" onclick={() => openSession(p.sessionId)}>{p.line}</button>
				{:else}
					<span class={line}>{p.line}</span>
				{/if}
			</span>
		</li>
	{/each}
</ol>
