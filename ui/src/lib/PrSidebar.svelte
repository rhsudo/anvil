<script lang="ts">
	// The Summary's side column (donor components/PrReadiness.tsx, PrActions.tsx and ConversationSidebar.tsx): merge
	// readiness and the PR actions, then reviewers with their verdicts, assignees, labels and milestone. The server
	// says what each action may do now and why not; every action waits for Forgejo, then shows the PR as it is after.
	import { ConnectError } from '@connectrpc/connect';
	import { pr } from '#lib/api.ts';
	import { field, ghost, primary, secondary, tones } from '#lib/ui.ts';
	import MergePanel from '#lib/MergePanel.svelte';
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
	/** The open confirmation: merge, auto-merge or close. */
	let confirm = $state<'merge' | 'auto-merge' | 'close' | ''>('');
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
		confirm = '';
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

	// Pickers: one open at a time; the candidates are read when the first opens.
	let picking = $state<'reviewers' | 'assignees' | 'labels' | 'milestone' | ''>('');
	let candidates = $state<GetPrCandidatesResponse>();
	let filter = $state('');

	async function pick(f: typeof picking) {
		picking = picking === f ? '' : f;
		filter = '';
		if (picking && !candidates) {
			try {
				candidates = await pr.getPrCandidates({ pr: prRef });
			} catch (e) {
				error = ConnectError.from(e).rawMessage;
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

	const verdictMark: Record<string, { mark: string; tone: string; label: string }> = {
		approved: { mark: '✓', tone: 'success', label: 'Approved' },
		'changes-requested': { mark: '✕', tone: 'danger', label: 'Changes requested' },
		commented: { mark: '💬', tone: 'muted', label: 'Commented' },
		dismissed: { mark: '–', tone: 'muted', label: 'Dismissed' },
		pending: { mark: '●', tone: 'warning', label: 'Review pending' }
	};
	const heading = 'text-[length:var(--type-caption)] font-semibold uppercase tracking-wide text-muted-foreground';
	const small = 'text-[length:var(--type-caption)]';
	const matches = (s: string) => s.toLowerCase().includes(filter.trim().toLowerCase());
</script>

{#snippet section(name: 'reviewers' | 'assignees' | 'labels' | 'milestone', title: string)}
	{@const why = actions?.editBlocked[name]}
	<div class="flex items-center justify-between">
		<h3 class={heading}>{title}</h3>
		<button type="button" class={ghost} disabled={!!why} title={why} aria-expanded={picking === name} onclick={() => pick(name)}>Edit</button>
	</div>
{/snippet}

{#snippet checklist(name: string, items: { id: string; text: string; on: boolean; color?: string }[])}
	<div class="flex flex-col gap-1 rounded-md border bg-card p-2" data-testid="picker-{name}">
		<input class={field} placeholder="Filter" aria-label="Filter {name}" bind:value={filter} />
		<ul class="max-h-48 overflow-auto">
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

<aside class="flex w-72 shrink-0 flex-col gap-4 overflow-y-auto" aria-label="Pull request actions" data-testid="pr-sidebar">
	{#if !actions}
		<p class="{small} text-muted-foreground">{error || 'Loading actions…'}</p>
	{:else}
		{@const a = actions}
		<section class="flex flex-col gap-2">
			<p class="font-medium {tones[a.readinessTone] ?? ''}" data-testid="readiness">{a.readinessLabel}</p>
			{#if a.readinessDetails.length}
				<ul class="list-disc pl-4 {small} text-muted-foreground">
					{#each a.readinessDetails as d (d)}<li>{d}</li>{/each}
				</ul>
			{/if}
			{#if a.autoMergeScheduled}<p class="{small} {tones.info}">Merges when its checks succeed.</p>{/if}
			{#if error}<p role="alert" class="{small} {tones.danger}">{error}</p>{/if}
			{#if confirm === 'merge' || confirm === 'auto-merge'}
				<MergePanel {prRef} actions={a} {headSha} auto={confirm === 'auto-merge'} ondone={done} oncancel={() => (confirm = '')} />
			{:else if confirm === 'close'}
				<div class="flex flex-col gap-2 rounded-md border bg-card p-3">
					<textarea class={field} rows="2" placeholder="Why close it? (optional)" aria-label="Closing comment" bind:value={comment}></textarea>
					<div class="flex gap-2">
						<button type="button" class={primary} disabled={!!busy} onclick={() => run('close', { comment })}>Close PR</button>
						<button type="button" class={ghost} onclick={() => (confirm = '')}>Cancel</button>
					</div>
				</div>
			{:else}
				<div class="flex flex-col gap-1.5">
					{#each kinds as k (k)}
						{@const why = a.blocked[k]}
						<button
							type="button"
							class={k === 'merge' ? primary : secondary}
							disabled={!!why || !!busy}
							title={why}
							onclick={() => (k === 'merge' || k === 'auto-merge' || k === 'close' ? (confirm = k) : run(k))}
							>{busy === k ? 'Working…' : words[k]}</button
						>
						{#if why}<p class="{small} -mt-1 text-muted-foreground">{why}</p>{/if}
					{/each}
				</div>
			{/if}
		</section>

		<section class="flex flex-col gap-1" data-testid="reviewers">
			{@render section('reviewers', 'Reviewers')}
			{#each a.reviewers as r (r.login)}
				{@const v = verdictMark[r.verdict] ?? verdictMark.pending}
				<p class="flex items-center gap-2 {small}"><span class={tones[v.tone]} title={v.label} aria-label={v.label}>{v.mark}</span>{r.login}</p>
			{:else}
				<p class="{small} text-muted-foreground">None yet</p>
			{/each}
			{#if picking === 'reviewers' && candidates}
				{@const on = new Set(a.reviewers.filter((r) => r.verdict === 'pending').map((r) => r.login))}
				{@render checklist('reviewers', candidates.reviewers.map((l) => ({ id: l, text: l, on: on.has(l) })))}
			{/if}
		</section>

		<section class="flex flex-col gap-1" data-testid="assignees">
			{@render section('assignees', 'Assignees')}
			{#each a.assignees as l (l)}<p class={small}>{l}</p>{:else}<p class="{small} text-muted-foreground">No one</p>{/each}
			{#if picking === 'assignees' && candidates}
				{@render checklist('assignees', candidates.assignees.map((l) => ({ id: l, text: l, on: a.assignees.includes(l) })))}
			{/if}
		</section>

		<section class="flex flex-col gap-1" data-testid="labels">
			{@render section('labels', 'Labels')}
			<div class="flex flex-wrap gap-1">
				{#each a.labels as l (l.id)}
					<span class="inline-flex items-center gap-1 rounded-full border px-2 {small}"><span class="size-2 rounded-full" style="background:#{l.color}"></span>{l.name}</span>
				{:else}
					<p class="{small} text-muted-foreground">None</p>
				{/each}
			</div>
			{#if picking === 'labels' && candidates}
				{@render checklist(
					'labels',
					candidates.labels.map((l) => ({ id: String(l.id), text: l.name, color: l.color, on: a.labels.some((x) => x.id === l.id) }))
				)}
			{/if}
		</section>

		<section class="flex flex-col gap-1" data-testid="milestone">
			{@render section('milestone', 'Milestone')}
			<p class="{small} {a.milestone ? '' : 'text-muted-foreground'}">{a.milestone?.title ?? 'None'}</p>
			{#if picking === 'milestone' && candidates}
				<select
					class={field}
					aria-label="Milestone"
					value={String(a.milestone?.id ?? 0n)}
					disabled={busy === 'milestone'}
					onchange={(e) => edit('milestone', [], [], BigInt(e.currentTarget.value))}
				>
					<option value="0">None</option>
					{#each candidates.milestones as m (m.id)}<option value={String(m.id)}>{m.title}</option>{/each}
				</select>
			{/if}
		</section>
	{/if}
</aside>
