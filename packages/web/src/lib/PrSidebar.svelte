<script lang="ts">
	// The Summary's side column (donor components/PrReadiness.tsx, PrActions.tsx and ConversationSidebar.tsx): merge
	// readiness and the PR actions, then reviewers with their verdicts, assignees, labels and milestone (pr/people.svelte.ts).
	// The actions are pr/actions.svelte.ts's.
	// The server says what each action may do now and why not; every action waits for Forgejo, then shows the PR as it is after.
	import { btn, Button, Checkbox, input, Inspector, press, SelectField, TextArea, type InspectorAction, type InspectorField } from '@anvil/design-system';
	import MergeSheet from '#lib/MergeSheet.svelte';
	import type { PrView } from '#lib/pr/state.svelte.ts';

	let { view }: { view: PrView } = $props();

	const people = $derived(view.people);
	const does = $derived(view.actions);
	const { actions, busy, candidates, candidatesError } = $derived(people);
	const error = $derived(people.error || does.error);
	$effect(() => people.follow());

	const small = 'font-sans text-[12px]';
</script>

{#snippet checklist(name: string)}
	<div class="flex flex-col gap-1 rounded-[var(--ds-radius)] border border-border bg-card p-2" data-testid="picker-{name}">
		<input class="{input} h-7" placeholder="Filter" aria-label="Filter {name}" bind:value={people.filter} />
		<ul class="m-0 max-h-48 list-none overflow-auto p-0">
			{#each people.choices as i (i.id)}
				<li>
					<Checkbox full class="py-0.5 {small}" checked={i.on} disabled={busy === name} onchange={() => people.toggle(i)}>
						{#if i.color}<span class="size-2.5 rounded-full" style="background:#{i.color}"></span>{/if}
						{i.text}
					</Checkbox>
				</li>
			{:else}
				<li class="{small} text-muted-foreground">Nothing to choose.</li>
			{/each}
		</ul>
	</div>
{/snippet}

<MergeSheet form={does.merge} />

<Inspector
	status={actions ? '' : error || 'Loading actions…'}
	readiness={people.readiness}
	actions={does.listed.map((a) => ({ ...a, primary: a.id === 'merge' }))}
	{busy}
	reviewers={people.reviewers}
	assignees={actions?.assignees}
	labels={actions?.labels.map((l) => ({ name: l.name, color: l.color }))}
	milestone={actions?.milestone?.title}
	editing={people.picking}
	editBlocked={actions?.editBlocked}
	unsupported={actions?.unsupported}
	onEdit={people.pick}
	onAction={(a: InspectorAction) => does.act(a.id)}
	confirming={does.closing}
>
	{#snippet confirm()}
		<div class="flex flex-col gap-2">
			{#if does.takesComment}<TextArea label="Closing comment" rows={2} placeholder="Why close it? (optional)" bind:value={does.comment} />{/if}
			<div class="flex gap-2">
				<button type="button" class={btn('primary')} disabled={!!busy} onclick={press(does.close)}>Close PR</button>
				<Button variant="ghost" onclick={() => (does.closing = false)}>Cancel</Button>
			</div>
		</div>
	{/snippet}
	{#snippet notice()}
		{#if actions?.autoMergeScheduled}<p class="m-0 text-[var(--color-info)]">Merges when its checks succeed.</p>{/if}
		{#each actions?.failedPushes ?? [] as f (f.remote)}
			<div class="flex flex-col items-start gap-1" data-testid="failed-push">
				<p role="alert" class="m-0 text-[var(--ds-danger)] [overflow-wrap:anywhere]">{f.base} didn't reach {f.remote}: {f.error}</p>
				<button type="button" class={btn()} disabled={!!busy} aria-label="Push again to {f.remote}" onclick={press(() => does.pushAgain(f.remote))}>Push again</button>
			</div>
		{/each}
		{#if error}<p role="alert" class="m-0 text-[var(--ds-danger)]">{error}</p>{/if}
	{/snippet}
	{#snippet picker(field: InspectorField)}
		{#if !candidates}
			<p class="m-0 {small} {candidatesError ? 'text-[var(--ds-danger)]' : 'text-muted-foreground'}" role={candidatesError ? 'alert' : 'status'}>
				{candidatesError || 'Loading…'}
			</p>
		{:else if field === 'milestone'}
			<SelectField label="Milestone" value={String(actions?.milestone?.id ?? 0n)} disabled={busy === 'milestone'} options={people.milestones} onchange={people.setMilestone} />
		{:else}
			{@render checklist(field)}
		{/if}
	{/snippet}
</Inspector>
