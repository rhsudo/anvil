<!-- A group's steps on the phone, in a sheet: what is done, the next one with its tick, and each check's last output. The computer's are GroupSteps. -->
<script lang="ts">
	import { Icon, phone, PhoneTextField, press } from '@anvil/design-system';
	import LeadText from '#lib/LeadText.svelte';
	import { shown } from '#lib/shown.svelte.ts';
	import { StepTicks } from '#lib/steps.svelte.ts';
	import { tickedLabel } from '#lib/ticked.ts';
	import type { GoalStep } from '../../client/anvil/v1/goal_pb.ts';

	let { goalId, steps, running, verifying, ontick }: { goalId: string; steps: GoalStep[]; running: boolean; verifying: string; ontick?: () => Promise<unknown> } = $props();

	const next = $derived(steps.find((s) => !s.doneMs)?.id);
	const ticks = new StepTicks(
		() => goalId,
		(id) => (ontick ? ontick() : shown(() => !!steps.find((s) => s.id === id)?.doneMs))
	);
	const quiet = 'text-[13px] leading-[1.5] text-muted-foreground';
</script>

{#snippet output(label: string, text: string)}
	<details>
		<summary class="flex min-h-11 cursor-pointer items-center {quiet}">{label}</summary>
		<pre class="max-h-60 overflow-auto rounded-[var(--ds-phone-radius)] bg-muted p-2.5 font-code text-[12px] whitespace-pre-wrap [overflow-wrap:anywhere]">{text}</pre>
	</details>
{/snippet}

{#if ticks.error}<p role="alert" class="pb-2 text-[14px] text-[var(--ds-danger)]">{ticks.error}</p>{/if}
<ol class="flex flex-col" aria-label="Steps">
	{#each steps as st (st.id)}
		{@const open = running && st.id === next && st.id !== verifying}
		<li class="flex gap-3 border-t border-border py-3.5 first:border-t-0 first:pt-0" data-testid="step">
			<span
				role="img"
				class="mt-0.5 grid size-5 flex-none place-items-center rounded-full border {st.doneMs ? 'border-[var(--ds-success)] bg-[var(--ds-success)] text-background' : st.id === next ? 'border-foreground' : 'border-muted-foreground/60'}"
				aria-label={st.doneMs ? 'done' : 'open'}
				>{#if st.doneMs}<Icon name="check" size={13} />{/if}</span
			>
			<div class="flex min-w-0 flex-1 flex-col gap-2">
				<LeadText id={st.id} text={st.text} quiet={!!st.doneMs} />
				<p class={quiet}>Check: <code class="font-mono text-[12px] [overflow-wrap:anywhere]">{st.manual ? 'evidence' : st.verify}</code></p>
				{#if running && st.id === verifying}
					<p role="status" class={quiet}>Checking… the agent is running its verify.</p>
				{:else if open && st.manual}
					<button type="button" class={phone.btn('primary')} disabled={ticks.busy} onclick={press(() => ticks.tick(st.id))}>Tick</button>
				{:else if open && ticks.past === st.id}
					<p class={quiet}>Mark this step done without its verify. Use it only when the verify can't pass: your reason goes in the pull request instead of "verify passed".</p>
					<div class="-mx-4"><PhoneTextField label="Why its verify can't pass" multiline bind:value={ticks.reason} /></div>
					<div class={phone.btns}>
						<button type="button" class={phone.btn()} onclick={ticks.stop}>Cancel</button>
						<button type="button" class={phone.btn('primary')} disabled={ticks.busy || !ticks.reason.trim()} onclick={press(() => ticks.tick(st.id, ticks.reason))}>Tick</button>
					</div>
				{:else if open}
					<button type="button" class={phone.btn()} onclick={() => (ticks.past = st.id)}>Tick with a reason…</button>
				{/if}
				{#if tickedLabel(st)}<p class={quiet}>{tickedLabel(st)}</p>{/if}
				{#if st.output}{@render output(st.manual ? "The session's report" : 'Output', st.output)}{/if}
				{#if st.run}
					<p class={quiet}><code class="font-mono text-[12px] [overflow-wrap:anywhere]">{st.run.command}</code> {st.run.passed ? 'passed' : 'failed'}</p>
					{@render output('Output', st.run.output)}
				{:else if st.manual && st.doneMs && st.output}
					<p class={quiet}>No test run recorded</p>
				{/if}
			</div>
		</li>
	{/each}
</ol>
