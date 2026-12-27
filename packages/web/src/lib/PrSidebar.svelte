<script lang="ts">
	// The Summary's side column (donor components/PrReadiness.tsx, PrActions.tsx and ConversationSidebar.tsx): merge
	// readiness and the PR actions, then reviewers with their verdicts, assignees, labels and milestone (pr/people.svelte.ts).
	// The server says what each action may do now and why not; every action waits for Forgejo, then shows the PR as it is after.
	import { ConnectError } from '@connectrpc/connect';
	import { pr } from '#lib/api.ts';
	import { btn, Button, Checkbox, input, Inspector, SelectField, TextArea, type InspectorAction, type InspectorField } from '@anvil/design-system';
	import MergeSheet from '#lib/MergeSheet.svelte';
	import type { PrView } from '#lib/pr/state.svelte.ts';
	import type { PrActions } from '../client/anvil/v1/pr_pb.ts';

	let {
		view,
		headSha
	}: {
		view: PrView;
		/** The head the page shows: actions are pinned to it. */
		headSha: string;
	} = $props();

	const people = $derived(view.people);
	const { actions, error, busy, candidates, candidatesError } = $derived(people);
	$effect(() => people.follow());

	/** The open confirmation: merge or auto-merge (a sheet), or close (in place of the actions). */
	let asking = $state<'merge' | 'auto-merge' | 'close' | ''>('');
	let merging = $state(false);
	let comment = $state('');

	function done(a: PrActions | undefined) {
		if (a) people.actions = a;
		asking = '';
		comment = '';
		people.error = '';
		view.reload();
	}

	async function run(kind: string, extra: { comment?: string } = {}) {
		const ref = view.prRef;
		people.busy = kind;
		people.error = '';
		try {
			const r = await pr.runPrAction({ pr: ref, kind, headSha, ...extra });
			if (ref === view.prRef) done(r.actions);
		} catch (e) {
			if (ref === view.prRef) people.error = ConnectError.from(e).rawMessage;
		} finally {
			if (ref === view.prRef) people.busy = '';
		}
	}

	const words: Record<string, string> = {
		merge: 'Merge',
		'auto-merge': 'Merge when checks succeed',
		'cancel-auto-merge': 'Cancel auto-merge',
		'update-merge': 'Update branch by merge',
		'update-rebase': 'Update branch by rebase',
		'mark-ready': 'Mark ready for review',
		'convert-draft': 'Convert to draft',
		close: 'Close',
		reopen: 'Reopen',
		'delete-branch': 'Delete branch'
	};
	/** The actions that fit the PR's state; the rest are not shown at all. */
	const kinds = $derived.by(() => {
		const a = actions;
		if (!a) return [];
		if (a.state !== 'open') return a.state === 'closed' ? ['reopen', 'delete-branch'] : ['delete-branch'];
		return [
			a.autoMergeScheduled ? 'cancel-auto-merge' : 'merge',
			...(a.blocked['auto-merge'] ? [] : ['auto-merge']),
			'update-merge',
			'update-rebase',
			a.draft ? 'mark-ready' : 'convert-draft',
			'close'
		];
	});

	/** The inspector's actions: the server's reason when one cannot run now; Merge is the primary one. */
	const listed = $derived<InspectorAction[]>(kinds.map((k) => ({ id: k, label: words[k], why: actions?.blocked[k], primary: k === 'merge' })));
	function act(action: InspectorAction) {
		if (action.id === 'merge' || action.id === 'auto-merge') {
			asking = action.id;
			merging = true;
		} else if (action.id === 'close') asking = 'close';
		else void run(action.id);
	}
	$effect(() => {
		if (!merging && (asking === 'merge' || asking === 'auto-merge')) asking = '';
	});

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

{#if actions}
	<MergeSheet bind:open={merging} prRef={view.prRef} actions={actions} {headSha} auto={asking === 'auto-merge'} ondone={done} />
{/if}

<Inspector
	status={actions ? '' : error || 'Loading actions…'}
	readiness={people.readiness}
	actions={listed}
	{busy}
	reviewers={people.reviewers}
	assignees={actions?.assignees}
	labels={actions?.labels.map((l) => ({ name: l.name, color: l.color }))}
	milestone={actions?.milestone?.title}
	editing={people.picking}
	editBlocked={actions?.editBlocked}
	onEdit={people.pick}
	onAction={act}
	confirming={asking === 'close'}
>
	{#snippet confirm()}
		<div class="flex flex-col gap-2">
			<TextArea label="Closing comment" rows={2} placeholder="Why close it? (optional)" bind:value={comment} />
			<div class="flex gap-2">
				<button type="button" class={btn('primary')} disabled={!!busy} onclick={() => run('close', { comment })}>Close PR</button>
				<Button variant="ghost" onclick={() => (asking = '')}>Cancel</Button>
			</div>
		</div>
	{/snippet}
	{#snippet notice()}
		{#if actions?.autoMergeScheduled}<p class="m-0 text-[var(--color-info)]">Merges when its checks succeed.</p>{/if}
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
