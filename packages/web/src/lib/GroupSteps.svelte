<!--
	A group's steps (goals/group-sessions): ✓ once its verify command passed or the reader ticked it, the next step as a
	checkbox while the group runs when it is manual (the reader checks it; Anvil decides), and each verify's last output.
	A manual step shows the session's report, then the test run Anvil kept for it, or that there was none.
	A next step with a verify command can be ticked too, only with a reason (its verify can't pass); the PR says so.
	While the agent runs a step's verify, that step says "Checking…" and can't be ticked.
	On the goal page and beside a group session's terminal.
-->
<script lang="ts">
	import { ConnectError } from '@connectrpc/connect';
	import { btn, Button, Checkbox, Icon, input } from '@anvil/design-system';
	import { goal } from './api.ts';
	import LeadText from './LeadText.svelte';
	import { tickedLabel } from './ticked.ts';
	import type { GoalStep } from '../client/anvil/v1/goal_pb.ts';

	let {
		goalId,
		steps,
		running,
		verifying = '',
		ontick
	}: { goalId: string; steps: GoalStep[]; running: boolean; verifying?: string; ontick?: () => void } = $props();

	const next = $derived(steps.find((s) => !s.doneMs)?.id);
	let error = $state('');
	let ticking = $state(false);
	/** The step being ticked past its verify, and the reader's reason. */
	let past = $state<string>();
	let reason = $state('');

	async function tick(stepId: string, why = '') {
		ticking = true;
		error = '';
		try {
			await goal.tickStep({ goalId, stepId, reason: why });
			past = undefined;
			reason = '';
			ontick?.();
		} catch (e) {
			error = ConnectError.from(e).rawMessage;
		} finally {
			ticking = false;
		}
	}
</script>

{#snippet box(label: string, text: string)}
	<details class="pl-[26px] text-[13px]">
		<summary class="cursor-pointer text-muted-foreground">{label}</summary>
		<pre class="max-h-60 overflow-auto rounded-md bg-muted p-2 font-code text-[12px] whitespace-pre-wrap">{text}</pre>
	</details>
{/snippet}

<!-- A checklist: each step under a thin line, what it does first, then its details and its check (a command, or "evidence"). -->
<ul class="m-0 flex list-none flex-col pl-0 text-[14px]">
	{#each steps as st (st.id)}
		<li class="flex flex-col gap-2 border-t border-[var(--ds-line)] py-3.5 first:border-t-0 first:pt-0 last:pb-0" data-testid="step">
			<div class="flex items-start gap-2.5">
				{#if running && st.manual && st.id === next}
					<Checkbox full disabled={ticking} onchange={() => tick(st.id)}><LeadText id={st.id} text={st.text} quiet={!!st.doneMs} /></Checkbox>
				{:else}
					<span
						class="mt-[3px] grid size-4 flex-none place-items-center rounded-full border {st.doneMs ? 'border-[var(--ds-success)] bg-[var(--ds-success)] text-background' : st.id === next ? 'border-foreground' : 'border-muted-foreground/60'}"
						aria-label={st.doneMs ? 'done' : 'open'}
						>{#if st.doneMs}<Icon name="check" size={10} />{/if}</span
					>
					<LeadText id={st.id} text={st.text} quiet={!!st.doneMs} />
				{/if}
			</div>
			<div class="flex flex-wrap items-center gap-x-3 gap-y-1 pl-[26px]">
				<span class="flex min-w-0 items-baseline gap-2 rounded-md border border-[var(--ds-line)] bg-background px-2 py-1 text-[12px] text-muted-foreground">
					Check
					<code class="min-w-0 font-mono [overflow-wrap:anywhere]">{st.manual ? 'evidence' : st.verify}</code>
				</span>
				{#if running && st.id === verifying}
					<span role="status" class="text-[13px] text-muted-foreground">Checking… the agent is running its verify.</span>
				{:else if running && !st.manual && st.id === next && past !== st.id}
					<button type="button" class={btn('ghost')} onclick={() => (past = st.id)}>Tick with a reason…</button>
				{/if}
			</div>
			{#if past === st.id && st.id !== verifying}
				<p class="m-0 pl-[26px] text-[13px] text-muted-foreground">
					Mark this step done without its verify. Use it only when the verify can't pass (wrong for this machine, say): your
					reason goes in the pull request instead of "verify passed".
				</p>
				<form
					class="flex items-center gap-1.5 pl-[26px]"
					onsubmit={(e) => {
						e.preventDefault();
						void tick(st.id, reason);
					}}
				>
					<input class="{input} flex-1" aria-label="Why its verify can't pass" placeholder="Why its verify can't pass" bind:value={reason} />
					<Button type="submit" disabled={ticking || !reason.trim()}>Tick</Button>
					<Button type="button" variant="ghost" onclick={() => ((past = undefined), (reason = ''))}>Cancel</Button>
				</form>
			{/if}
			{#if tickedLabel(st)}<span class="pl-[26px] text-[13px] text-muted-foreground">{tickedLabel(st)}</span>{/if}
			{#if st.output}{@render box(st.manual ? "The session's report" : 'Output', st.output)}{/if}
			{#if st.run}
				<p class="m-0 pl-[26px] text-[13px] text-muted-foreground"><code class="font-mono text-[12px] [overflow-wrap:anywhere]">{st.run.command}</code> {st.run.passed ? 'passed' : 'failed'}</p>
				{@render box('Output', st.run.output)}
			{:else if st.manual && st.doneMs && st.output}
				<span class="pl-[26px] text-[13px] text-muted-foreground">No test run recorded</span>
			{/if}
		</li>
	{/each}
</ul>
{#if error}<p role="alert" class="text-[var(--ds-danger)]">{error}</p>{/if}
