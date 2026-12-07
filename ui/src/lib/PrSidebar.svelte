<script lang="ts">
	// The Summary's side column (donor components/PrReadiness.tsx, PrActions.tsx and ConversationSidebar.tsx): merge
	// readiness and the PR actions, then reviewers with their verdicts, assignees, labels and milestone. The server
	// says what each action may do now and why not; every action waits for Forgejo, then shows the PR as it is after.
	import { ConnectError } from '@connectrpc/connect';
	import { pr } from '#lib/api.ts';
	import { Button, Inspector, SelectField, TextArea, btn, input, type InspectorAction, type InspectorField, type Tone } from '@anvil/design-system';
	import MergeSheet from '#lib/MergeSheet.svelte';
	import type { GetPrCandidatesResponse, PrActions } from '../client/anvil/v1/pr_pb.ts';

	let {
		prRef,
		headSha,
		updatedAt,
		onchanged
	}: {
		prRef: { owner: string; repo: string; index: number };
		/** The head the page shows: actions are pinned to it. */
		headSha: string;
		/** The PR's update time: a change reads the actions again. */
		updatedAt: string;
		/** After a write: the page reads the PR again (state badge, title). */
		onchanged: () => void;
	} = $props();

	let actions = $state<PrActions>();
	let error = $state('');
	let busy = $state('');
	/** The open confirmation: merge or auto-merge (a sheet), or close (in place of the actions). */
	let asking = $state<'merge' | 'auto-merge' | 'close' | ''>('');
	let merging = $state(false);
	let comment = $state('');

	$effect(() => {
		const ref = prRef;
		void updatedAt;
		let current = true;
		pr.getPrActions({ pr: ref })
			.then((r) => current && (actions = r.actions))
			.catch((e) => current && (error = ConnectError.from(e).rawMessage));
		return () => (current = false);
	});

	/** Re-reads the actions; a state Forgejo changed on its own (an auto-merge ran) reloads the page too. */
	async function refresh(ref: typeof prRef) {
		try {
			const a = (await pr.getPrActions({ pr: ref })).actions;
			if (!a || ref !== prRef) return;
			const moved = a.state !== actions?.state || a.headSha !== actions?.headSha;
			actions = a;
			if (moved) onchanged();
		} catch {
			// The next change tries again; the last answer stays.
		}
	}

	// While the PR is open, its checks are followed (the Checks tab's stream: every 2 s while one runs, else 15 s);
	// when their tally or the head changes, readiness and the actions are read again.
	const open = $derived(actions?.state === 'open');
	$effect(() => {
		const ref = prRef;
		if (!open) return;
		const abort = new AbortController();
		let last = '';
		void (async () => {
			try {
				for await (const m of pr.watchChecks({ pr: ref }, { signal: abort.signal })) {
					// The first answer counts too: the checks may have finished between the actions' read and it.
					const key = `${m.checks?.headSha}|${m.checks?.summary}`;
					// A scheduled merge runs a moment after the checks pass: keep reading until it has.
					if (key !== last || actions?.autoMergeScheduled) void refresh(ref);
					last = key;
				}
			} catch {
				// Stopped (left the page, or Forgejo failed): the sidebar keeps its last answer.
			}
		})();
		return () => abort.abort();
	});

	function done(a: PrActions | undefined) {
		if (a) actions = a;
		asking = '';
		comment = '';
		error = '';
		onchanged();
	}

	async function run(kind: string, extra: { comment?: string } = {}) {
		busy = kind;
		error = '';
		try {
			done((await pr.runPrAction({ pr: prRef, kind, headSha, ...extra })).actions);
		} catch (e) {
			error = ConnectError.from(e).rawMessage;
		} finally {
			busy = '';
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

	/** The server's readiness words to the design system's tones. */
	const tone: Record<string, Tone> = { success: 'ok', danger: 'danger', warning: 'warn', info: 'info', muted: 'draft' };

	// Pickers: one open at a time; the candidates are read when the first opens.
	let picking = $state<InspectorField | ''>('');
	let candidates = $state<GetPrCandidatesResponse>();
	/** Why the candidates could not be read; the open picker says it. */
	let candidatesError = $state('');
	let filter = $state('');

	async function pick(f: typeof picking) {
		picking = picking === f ? '' : f;
		filter = '';
		if (picking && !candidates) {
			candidatesError = '';
			try {
				candidates = await pr.getPrCandidates({ pr: prRef });
			} catch (e) {
				candidatesError = ConnectError.from(e).rawMessage;
			}
		}
	}

	async function edit(field: string, add: string[], remove: string[], milestoneId = 0n) {
		busy = field;
		error = '';
		try {
			const r = await pr.editPrPeople({ pr: prRef, field, add, remove, milestoneId });
			if (r.actions) actions = r.actions;
			onchanged();
		} catch (e) {
			error = ConnectError.from(e).rawMessage;
		} finally {
			busy = '';
		}
	}

	const small = 'font-sans text-[12px]';
	const matches = (s: string) => s.toLowerCase().includes(filter.trim().toLowerCase());
	const verdicts = ['approved', 'changes-requested', 'commented', 'dismissed', 'pending'] as const;
	const verdictOf = (v: string) => verdicts.find((x) => x === v) ?? 'pending';
</script>

{#snippet checklist(name: string, items: { id: string; text: string; on: boolean; color?: string }[])}
	<div class="flex flex-col gap-1 rounded-[var(--ds-radius)] border border-border bg-card p-2" data-testid="picker-{name}">
		<input class="{input} h-7" placeholder="Filter" aria-label="Filter {name}" bind:value={filter} />
		<ul class="m-0 max-h-48 list-none overflow-auto p-0">
			{#each items.filter((i) => matches(i.text)) as i (i.id)}
				<li>
					<label class="flex items-center gap-2 py-0.5 {small}">
						<input type="checkbox" checked={i.on} disabled={busy === name} onchange={() => edit(name, i.on ? [] : [i.id], i.on ? [i.id] : [])} />
						{#if i.color}<span class="size-2.5 rounded-full" style="background:#{i.color}"></span>{/if}
						{i.text}
					</label>
				</li>
			{:else}
				<li class="{small} text-muted-foreground">Nothing to choose.</li>
			{/each}
		</ul>
	</div>
{/snippet}

{#if actions}
	<MergeSheet bind:open={merging} {prRef} actions={actions} {headSha} auto={asking === 'auto-merge'} ondone={done} />
{/if}

<Inspector
	status={actions ? '' : error || 'Loading actions…'}
	readiness={actions && { label: actions.readinessLabel, tone: tone[actions.readinessTone] ?? 'draft', details: actions.readinessDetails }}
	actions={listed}
	{busy}
	reviewers={actions?.reviewers.map((r) => ({ login: r.login, verdict: verdictOf(r.verdict) }))}
	assignees={actions?.assignees}
	labels={actions?.labels.map((l) => ({ name: l.name, color: l.color }))}
	milestone={actions?.milestone?.title}
	editing={picking}
	editBlocked={actions?.editBlocked}
	onEdit={pick}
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
		{@const a = actions}
		{#if !candidates}
			<p class="m-0 {small} {candidatesError ? 'text-[var(--ds-danger)]' : 'text-muted-foreground'}" role={candidatesError ? 'alert' : 'status'}>
				{candidatesError || 'Loading…'}
			</p>
		{:else if a}
			{#if field === 'reviewers'}
				{@const on = new Set(a.reviewers.filter((r) => r.verdict === 'pending').map((r) => r.login))}
				{@render checklist('reviewers', candidates.reviewers.map((l) => ({ id: l, text: l, on: on.has(l) })))}
			{:else if field === 'assignees'}
				{@render checklist('assignees', candidates.assignees.map((l) => ({ id: l, text: l, on: a.assignees.includes(l) })))}
			{:else if field === 'labels'}
				{@render checklist(
					'labels',
					candidates.labels.map((l) => ({ id: String(l.id), text: l.name, color: l.color, on: a.labels.some((x) => x.id === l.id) }))
				)}
			{:else}
				<SelectField
					label="Milestone"
					value={String(a.milestone?.id ?? 0n)}
					disabled={busy === 'milestone'}
					options={[{ value: '0', label: 'None' }, ...candidates.milestones.map((m) => ({ value: String(m.id), label: m.title }))]}
					onchange={(v: string) => edit('milestone', [], [], BigInt(v))}
				/>
			{/if}
		{/if}
	{/snippet}
</Inspector>
