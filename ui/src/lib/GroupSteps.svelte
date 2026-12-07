<!--
	A group's steps (goals/group-sessions): ✓ once its verify command passed or the reader ticked it, the next step as a
	checkbox while the group runs when it is manual (the reader checks it; Anvil decides), and each verify's last output.
	On the goal page and beside a group session's terminal.
-->
<script lang="ts">
	import { ConnectError } from '@connectrpc/connect';
	import { goal } from './api.ts';
	import type { GoalStep } from '../client/anvil/v1/goal_pb.ts';

	let { goalId, steps, running, ontick }: { goalId: string; steps: GoalStep[]; running: boolean; ontick?: () => void } = $props();

	const next = $derived(steps.find((s) => !s.doneMs)?.id);
	let error = $state('');
	let ticking = $state(false);

	async function tick(stepId: string) {
		ticking = true;
		error = '';
		try {
			await goal.tickStep({ goalId, stepId });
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
				<span class="text-muted-foreground">— {st.manual ? 'manual' : st.verify}</span>
			</span>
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
