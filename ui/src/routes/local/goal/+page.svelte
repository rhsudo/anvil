<!--
	One goal (goals/group-sessions): its state and links, its groups with their steps and one button each (Start group,
	Open session, Group done, or why it is locked; Anvil decides), what its finish_group runs and whether it passed, Skip
	for a red test that fails on the base too, your corrections, End goal here and Continue as new goal, and each stage
	(interview, facts, plan, a group's plan and its review before Close) as markdown. Export as markdown downloads the
	whole goal.
-->
<script lang="ts">
	import { page } from '$app/state';
	import { resolve } from '$app/paths';
	import { goto } from '$app/navigation';
	import { ConnectError } from '@connectrpc/connect';
	import { fences } from '#lib/diagrams/fences.ts';
	import { goal } from '#lib/api.ts';
	import GroupSteps from '#lib/GroupSteps.svelte';
	import { btn, fieldLabel, input, textarea, Toolbar } from '@anvil/design-system';
	import type { GetGoalResponse } from '../../../client/anvil/v1/goal_pb.ts';

	const id = $derived(page.url.searchParams.get('id') ?? '');
	let got = $state<GetGoalResponse>();
	let error = $state('');
	let busy = $state(false);
	let reason = $state('');
	let correction = $state('');
	let replaces = $state('');
	/** The reason typed for skipping each red test command, by group and command. */
	let skipReason = $state<Record<string, string>>({});
	const finishing: Record<string, string> = { tests: 'running the touched tests', base: 'running the red tests on the base', review: 'reviewing the commits' };

	async function act(work: () => Promise<unknown>) {
		busy = true;
		error = '';
		try {
			await work();
			got = await goal.getGoal({ id });
		} catch (e) {
			error = ConnectError.from(e).rawMessage;
		} finally {
			busy = false;
		}
	}
	$effect(() => {
		if (id) void act(async () => {});
	});
	// A group waiting on its PR: GetGoal checks Forgejo, so read again every minute until it merges.
	const waiting = $derived(got?.groups.some((x) => x.state === 'closed' && x.prUrl) ?? false);
	$effect(() => {
		if (!waiting) return;
		const timer = setInterval(() => void act(async () => {}), 60_000);
		return () => clearInterval(timer);
	});

	const g = $derived(got?.goal);
	const goalLink = (other: string) => `${resolve('/local/goal')}?id=${encodeURIComponent(other)}`;
	function decision(stage: string, json: string) {
		const j = JSON.parse(json || '{}') as { decision?: string; group?: number };
		if (stage === 'review') return `group ${j.group}`;
		return (j.decision ?? 'not decided').replaceAll('_', ' ');
	}
	/** Group `n`'s plan-mode plan, once approved in Anvil (the draft gate): its latest draft if approved, else none. */
	function approvedDraft(n: number) {
		const latest = (got?.stages ?? [])
			.filter((s) => s.stage === 'draft')
			.map((s) => ({ s, j: JSON.parse(s.json || '{}') as { decision?: string; proposal?: { group?: number } } }))
			.filter(({ j }) => j.proposal?.group === n)
			.sort((a, b) => b.s.n - a.s.n)[0];
		return latest?.j.decision?.startsWith('approved') ? [latest.s] : [];
	}

	async function continueAs(kind: string) {
		await act(async () => {
			const r = await goal.continueGoal({ id, kind });
			// eslint-disable-next-line svelte/no-navigation-without-resolve -- the route is resolved; only the query differs
			await goto(`${resolve('/local/terminal')}?id=${encodeURIComponent(r.sessionId)}`);
		});
	}

	async function startGroup(n: number, kind: string) {
		await act(async () => {
			const r = await goal.startGroup({ goalId: id, n, kind });
			// eslint-disable-next-line svelte/no-navigation-without-resolve -- the route is resolved; only the query differs
			await goto(`${resolve('/local/terminal')}?id=${encodeURIComponent(r.sessionId)}`);
		});
	}

	function exportMarkdown() {
		if (!got?.goal) return;
		const a = document.createElement('a');
		a.href = URL.createObjectURL(new Blob([got.markdown], { type: 'text/markdown' }));
		a.download = `${got.goal.slug || 'goal'}.md`;
		a.click();
		URL.revokeObjectURL(a.href);
	}
</script>

<svelte:head><title>{g?.title ?? 'Goal'} · Anvil</title></svelte:head>

<div class="grid h-full min-h-0 grid-cols-[minmax(0,1fr)] grid-rows-[auto_minmax(0,1fr)]">
	<Toolbar title={g?.title ?? 'Goal'}>
		{#snippet lead()}<a class="font-mono text-[11px] uppercase tracking-[.06em] text-muted-foreground hover:text-foreground" href={resolve('/goals')}>← Goals</a>{/snippet}
		{#if got && g}<button type="button" class={btn()} onclick={exportMarkdown}>Export as markdown</button>{/if}
	</Toolbar>
	<div class="min-h-0 overflow-y-auto">
		<div class="mx-auto flex max-w-5xl flex-col gap-4 px-6 pt-4 pb-8">
			{#if error}<p role="alert" class="text-[var(--ds-danger)]">{error}</p>{/if}
			{#if got && g}
				<p class="flex flex-wrap gap-x-3 text-[length:var(--type-control)] text-muted-foreground">
					<span data-testid="goal-state">{g.progress.replaceAll('_', ' ')}</span>
					<span>{g.cwd}</span>
					<a class="underline" href="{resolve('/local/issue')}?id={encodeURIComponent(g.issueId)}">Issue: {g.issueTitle}</a>
					<!-- eslint-disable-next-line svelte/no-navigation-without-resolve -- goalLink() resolves the route -->
					{#if g.continuesId}<a class="underline" href={goalLink(g.continuesId)}>Continues an earlier goal</a>{/if}
					<!-- eslint-disable-next-line svelte/no-navigation-without-resolve -- goalLink() resolves the route -->
					{#if g.continuedById}<a class="underline" href={goalLink(g.continuedById)}>Continued by a new goal</a>{/if}
					{#if g.sessionId && g.progress === 'setup'}<a class="underline" href="{resolve('/local/terminal')}?id={encodeURIComponent(g.sessionId)}">Open the setup session</a>{/if}
				</p>
				{#if g.endedReason}<p>Ended here: {g.endedReason}</p>{/if}

				{#if got.groups.length}
					<section class="flex flex-col gap-3" aria-label="Groups">
						<h2 class="font-semibold">Groups</h2>
						{#each got.groups as x (x.n)}
							<div class="flex flex-col gap-1 rounded-md border p-3" data-testid="group">
								<h3 class="font-medium">Group {x.n}: {x.title} <span class="text-[length:var(--type-caption)] text-muted-foreground">· {x.state.replaceAll('_', ' ')}</span></h3>
								{#if x.summary}<p class="text-[length:var(--type-control)] text-muted-foreground whitespace-pre-line">{x.summary}</p>{/if}
								<GroupSteps goalId={id} steps={x.steps} running={x.state === 'running'} ontick={() => act(async () => {})} />
								{#each approvedDraft(x.n) as approved (approved.n)}
									<details class="rounded-md border p-2" data-testid="approved-draft">
										<summary class="cursor-pointer text-[length:var(--type-control)]">Approved plan</summary>
										<div {@attach fences} class="anvil-markdown mt-2">
											<!-- eslint-disable-next-line svelte/no-at-html-tags -- rendered and sanitized on the server (anvil_core::markdown) -->
											{@html approved.html}
										</div>
									</details>
								{/each}
								{#if x.finishing}
									<p class="text-[length:var(--type-control)]" role="status">finish_group: {finishing[x.finishing] ?? x.finishing}…</p>
								{:else if x.finished && x.state === 'running'}
									<p class="text-[length:var(--type-control)]" data-testid="finished">finish_group passed: the session can Close.</p>
								{/if}
								{#each x.skippable as command (command)}
									<form
										class="flex flex-wrap items-end gap-2"
										aria-label="Skip {command}"
										onsubmit={(e) => {
											e.preventDefault();
											void act(() => goal.skipTest({ goalId: id, n: x.n, command, reason: skipReason[`${x.n} ${command}`] ?? '' }));
										}}
									>
										<label class="flex min-w-0 flex-1 flex-col gap-1">
											<span class={fieldLabel}><code>{command}</code> fails on the base too. Why may it be skipped?</span>
											<input class={input} bind:value={skipReason[`${x.n} ${command}`]} />
										</label>
										<button type="submit" class={btn()} disabled={busy || !skipReason[`${x.n} ${command}`]?.trim()}>Skip</button>
									</form>
								{/each}
								{#each x.skips as skip (skip)}
									<p class="text-[length:var(--type-control)] text-muted-foreground">Skipped: {skip}</p>
								{/each}
								{#if x.notes}<p class="text-[length:var(--type-control)]">Notes: {x.notes}</p>{/if}
								{#if x.patchPath}<p class="text-[length:var(--type-control)] text-muted-foreground">Cancelled work saved as {x.patchPath}</p>{/if}
								<!-- eslint-disable-next-line svelte/no-navigation-without-resolve -- the group's PR on Forgejo -->
								{#if x.prUrl}<a class="underline" href={x.prUrl} target="_blank" rel="noreferrer">PR</a>{/if}
								{#each got.deviations.filter((d) => d.groupN === x.n) as d (d.createdMs)}
									<p class="text-[length:var(--type-control)]">Deviation: {d.text}</p>
								{/each}
								{#if got.history.some((h) => h.groupN === x.n)}
									<ul class="text-[length:var(--type-control)]" data-testid="group-history" aria-label="Group {x.n}'s PR history">
										{#each got.history.filter((h) => h.groupN === x.n) as h, i (i)}
											<li><span class="text-muted-foreground">{new Date(Number(h.atMs)).toLocaleString()}</span> {h.text}</li>
										{/each}
									</ul>
								{/if}
								<div class="flex flex-wrap items-center gap-2" data-testid="group-action">
									{#if x.state === 'running' && x.sessionId}
										<a class={btn('primary')} href="{resolve('/local/terminal')}?id={encodeURIComponent(x.sessionId)}">Open session</a>
									{:else if x.state === 'closed'}
										<button type="button" class={btn()} disabled={busy} onclick={() => act(() => goal.groupDone({ goalId: id, n: x.n }))}>Group done</button>
										{#if x.prUrl}
											<span class="text-[length:var(--type-control)] text-muted-foreground">Waiting for its PR to merge (checked every minute). Group done without the merge: the next group starts from this group's branch.</span>
										{:else}
											<span class="text-[length:var(--type-control)] text-[var(--ds-warning)]">Nothing is merged: the next group starts from this group's branch.</span>
										{/if}
									{:else if x.state === 'not_started' && !x.locked}
										<button type="button" class={btn('primary')} disabled={busy} onclick={() => startGroup(x.n, 'claude')}>Start group with Claude Code</button>
										<button type="button" class={btn()} disabled={busy} onclick={() => startGroup(x.n, 'pi')}>Start with pi</button>
									{:else if x.state === 'not_started'}
										<span class="text-[length:var(--type-control)] text-muted-foreground">{x.locked}</span>
									{/if}
								</div>
							</div>
						{/each}
					</section>
				{/if}

				<section class="flex flex-col gap-2" aria-label="Corrections">
					<h2 class="font-semibold">Corrections</h2>
					{#if got.corrections.length}
						<ul class="flex flex-col gap-1 text-[length:var(--type-control)]">
							{#each got.corrections as c (c.createdMs)}
								<li data-testid="correction">
									<span class="text-muted-foreground">{new Date(Number(c.createdMs)).toLocaleDateString()}:</span>
									{c.text}
									{#if c.replaces}<span class="text-muted-foreground">(replaces “{c.replaces}”)</span>{/if}
								</li>
							{/each}
						</ul>
					{/if}
					<form
						class="flex flex-col gap-2"
						onsubmit={(e) => {
							e.preventDefault();
							void act(() => goal.addCorrection({ id, text: correction, replaces })).then(() => {
								if (!error) correction = replaces = '';
							});
						}}
					>
						<label class="flex flex-col gap-1"><span class={fieldLabel}>Correction</span><textarea class={textarea} rows="2" bind:value={correction}></textarea></label>
						<label class="flex flex-col gap-1"><span class={fieldLabel}>The plan's wording it replaces (optional)</span><input class={input} bind:value={replaces} /></label>
						<button type="submit" class="{btn()} self-start" disabled={busy || !correction.trim()}>Add correction</button>
					</form>
				</section>

				{#if g.progress === 'ready'}
					<form
						class="flex flex-col gap-2"
						aria-label="End goal"
						onsubmit={(e) => {
							e.preventDefault();
							void act(() => goal.endGoal({ id, reason }));
						}}
					>
						<label class="flex flex-col gap-1"><span class={fieldLabel}>Why it ends here</span><textarea class={textarea} rows="2" bind:value={reason}></textarea></label>
						<button type="submit" class="{btn()} self-start" disabled={busy || !reason.trim()}>End goal here</button>
					</form>
				{/if}
				{#if g.progress === 'ended' || g.progress === 'done'}
					<div class="flex flex-wrap gap-2">
						<button type="button" class={btn('primary')} disabled={busy} onclick={() => continueAs('claude')}>Continue as new goal with Claude Code</button>
						<button type="button" class={btn()} disabled={busy} onclick={() => continueAs('pi')}>Continue with pi</button>
					</div>
				{/if}

				{#each got.stages as s (`${s.stage}/${s.n}`)}
					<details class="rounded-md border p-2" data-testid="stage">
						<summary class="cursor-pointer font-medium">{s.stage} {s.n}: {decision(s.stage, s.json)}</summary>
						<div {@attach fences} class="anvil-markdown mt-2">
							<!-- eslint-disable-next-line svelte/no-at-html-tags -- rendered and sanitized on the server (anvil_core::markdown) -->
							{@html s.html}
						</div>
					</details>
				{/each}
			{/if}
		</div>
	</div>
</div>
