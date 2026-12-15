<!--
	A group's steps (goals/group-sessions): ✓ once its verify command passed or the reader ticked it, the next step as a
	checkbox while the group runs when it is manual (the reader checks it; Anvil decides), and each verify's last output.
	A next step with a verify command can be ticked too, only with a reason (its verify can't pass); the PR says so.
	While the agent runs a step's verify, that step says "Checking…" and can't be ticked.
	On the goal page and beside a group session's terminal.
-->
<script lang="ts">
	import { ConnectError } from '@connectrpc/connect';
	import { Button, btn, input } from '@anvil/design-system';
	import { goal } from './api.ts';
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

<ul class="flex flex-col gap-1 text-[length:var(--type-control)]">
	{#each steps as st (st.id)}
		<li class="flex flex-col gap-0.5" data-testid="step">
			<span>
				{#if running && st.manual && st.id === next}
					<label class="inline-flex items-center gap-1.5"><input type="checkbox" disabled={ticking} onchange={() => tick(st.id)} />{st.id} {st.text}</label>
				{:else}
					<span aria-label={st.doneMs ? 'done' : 'open'}>{st.doneMs ? '✓' : '○'}</span>
					{st.id} {st.text}
				{/if}
				<span class="text-muted-foreground">— {st.manual ? 'evidence' : st.verify}</span>
				{#if running && st.id === verifying}
					<span role="status" class="text-muted-foreground">Checking… the agent is running its verify.</span>
				{:else if running && !st.manual && st.id === next && past !== st.id}
					<button type="button" class={btn('ghost')} onclick={() => (past = st.id)}>Tick with a reason…</button>
				{/if}
			</span>
			{#if past === st.id && st.id !== verifying}
				<p class="m-0 text-muted-foreground">
					Mark this step done without its verify. Use it only when the verify can't pass (wrong for this machine, say): your
					reason goes in the pull request instead of "verify passed".
				</p>
				<form
					class="flex items-center gap-1.5"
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
			{#if tickedLabel(st)}<span class="text-muted-foreground">{tickedLabel(st)}</span>{/if}
			{#if st.output}
				<details>
					<summary class="cursor-pointer text-muted-foreground">Output</summary>
					<pre class="max-h-60 overflow-auto rounded-md bg-muted p-2 font-code text-[12px] whitespace-pre-wrap">{st.output}</pre>
				</details>
			{/if}
		</li>
	{/each}
</ul>
{#if error}<p role="alert" class="text-[var(--ds-danger)]">{error}</p>{/if}
