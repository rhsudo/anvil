<!--
  @component
  A goal's verifier rounds (goals/a-verifier-agent-per-goal-it-proves-each): each round's head, CI, fact and finding
  verdicts and its conclusion, newest first, with Verify again and, for a running round, Stop (invariant 6).
-->
<script lang="ts">
	import { btn, tag, toneText, type Tone } from '@anvil/design-system';
	import { openSession } from '#lib/terminals.svelte.ts';
	import type { VerifyRound } from '../client/anvil/v1/goal_pb.ts';

	let {
		rounds,
		busy,
		canVerify,
		onverify,
		onstop,
	}: {
		rounds: VerifyRound[];
		busy: boolean;
		/** No group runs: Verify again may start a round. */
		canVerify: boolean;
		onverify: () => void;
		onstop: () => void;
	} = $props();

	const CONCLUSION: Record<string, Tone> = { approved: 'ok', rejected: 'danger', held: 'warn', stopped: 'muted', '': 'info' };
	const VERDICT: Record<string, Tone> = { APPROVE: 'ok', REJECT: 'danger', INCOMPLETE: 'warn', LIMIT: 'warn', Confirmed: 'danger', Partly: 'warn', 'Not a bug': 'muted', Intended: 'muted' };
	const CI: Record<string, Tone> = { green: 'ok', red: 'danger', none: 'muted' };
	const caption = 'text-[length:var(--type-control)] text-muted-foreground';
	const newest = $derived([...rounds].sort((a, b) => b.n - a.n));
	const running = $derived(rounds.find((r) => !r.endedMs));
</script>

<section aria-label="Verifier rounds" class="border-b border-border/50">
	<div class="flex h-11 items-center gap-3 bg-card px-6">
		<h2 class="m-0 min-w-0 flex-1 text-[15px] font-semibold">Verifier <span class="font-mono text-[12px] text-muted-foreground">{rounds.length}</span></h2>
		{#if running}
			{#if running.sessionId}<button type="button" class={btn()} onclick={() => openSession(running.sessionId)}>Open session</button>{/if}
			<button type="button" class={btn()} disabled={busy} onclick={onstop}>Stop</button>
		{:else}
			<button type="button" class={btn('primary')} disabled={busy || !canVerify} onclick={onverify}>Verify again</button>
		{/if}
	</div>
	{#each newest as r (r.n)}
		<div class="flex flex-col gap-2 border-t border-border/50 px-6 py-3" data-testid="verify-round">
			<div class="flex flex-wrap items-center gap-2 text-[length:var(--type-control)]">
				<span class="font-semibold">Round {r.n}</span>
				<span class="{tag} {toneText(CONCLUSION[r.conclusion] ?? 'muted')}">{r.conclusion || 'running'}</span>
				{#if r.head}<code class={caption}>{r.head.slice(0, 10)}</code>{/if}
				<span class="{tag} {toneText(CI[r.ci] ?? 'muted')}">CI {r.ci || 'unknown'}</span>
			</div>
			{#if r.ciRed}<pre class="m-0 whitespace-pre-wrap {caption}">{r.ciRed}</pre>{/if}
			{#if r.facts.length}
				<ul class="m-0 flex list-none flex-col gap-1 pl-0 text-[length:var(--type-control)]" aria-label="Round {r.n}'s facts">
					{#each r.facts as f (f.factId)}
						<li data-testid="fact-verdict">
							<span class="{tag} {toneText(VERDICT[f.verdict] ?? 'muted')}">{f.verdict}</span>
							Fact {f.factId}: {f.evidence}
							{#if f.verdict === 'REJECT'}<span class="text-muted-foreground">(expected {f.expected}; got {f.got})</span>{/if}
						</li>
					{/each}
				</ul>
			{/if}
			{#if r.findingsTotal}
				<details class="border-y border-border/50">
					<summary class="cursor-pointer py-1.5 text-[length:var(--type-control)]">Review: {r.findingsTotal} finding{r.findingsTotal === 1 ? '' : 's'}</summary>
					<ol class="m-0 flex flex-col gap-1 py-1.5 pl-5 text-[length:var(--type-control)]" aria-label="Round {r.n}'s finding verdicts">
						{#each r.findingVerdicts as v (v.finding)}
							<li value={v.finding} data-testid="finding-verdict"><span class="{tag} {toneText(VERDICT[v.verdict] ?? 'muted')}">{v.verdict}</span> {v.evidence}</li>
						{/each}
					</ol>
					<pre class="m-0 pb-2 whitespace-pre-wrap {caption}">{r.review}</pre>
				</details>
			{:else if r.head}
				<p class="m-0 {caption}">The review found nothing.</p>
			{/if}
		</div>
	{/each}
</section>
