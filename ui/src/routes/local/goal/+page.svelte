<!--
	One goal (goals/group-sessions): its state and links, Start goal (Resume goal once a group has run) for its next
	group while none runs, its groups with their steps (Open session or why it is locked, and Group done for any group
	not done and not waiting on an open PR; Anvil decides), "All groups complete" with the PR once every group is in, what its finish_group runs and whether it passed, Skip
	for a red test that fails on the base too, your corrections, End goal here and Continue as new goal, and each stage
	(interview, facts, plan, a group's plan and its checkpoint: commits, CI, review and verdicts) as markdown. Copy as Markdown copies the
	whole goal.
-->
<script lang="ts">
	import { page } from '$app/state';
	import { resolve } from '$app/paths';
	import { localPr, prHref, prLabel } from '#lib/prLinks.ts';
	import { openSession, showInDock } from '#lib/terminals.svelte.ts';
	import { inboxList } from '#lib/inbox.svelte.ts';
	import { ConnectError } from '@connectrpc/connect';
	import { fences } from '#lib/diagrams/fences.ts';
	import { goal, issue, work } from '#lib/api.ts';
	import GroupSteps from '#lib/GroupSteps.svelte';
	import Stats from '#lib/Stats.svelte';
	import { btn, fieldLabel, tag, toneText, Toolbar, type Tone } from '@anvil/design-system';
	import Editor from '#lib/Editor.svelte';
	import type { GetGoalResponse, GoalGroupCounts } from '../../../client/anvil/v1/goal_pb.ts';
	import { stateWord } from '#lib/duration.ts';

	const id = $derived(page.url.searchParams.get('id') ?? '');
	let got = $state<GetGoalResponse>();
	/** The goal's states' tones and words for its Stats: setup, each group, waiting, done or ended. */
	const statTones = $derived(
		Object.fromEntries(
			(got?.stats?.totals ?? []).map((t): [string, Tone] => [
				t.state,
				t.state.startsWith('group ') ? 'info' : t.state === 'setup' ? 'warn' : t.state === 'done' ? 'open' : 'muted'
			])
		)
	);
	const statWords = $derived(Object.fromEntries((got?.stats?.totals ?? []).map((t) => [t.state, t.state[0].toUpperCase() + t.state.slice(1)])));
	let error = $state('');
	let busy = $state(false);
	let reason = $state('');
	let correction = $state('');
	let replaces = $state('');
	/** The Corrections form shows when asked for. */
	let adding = $state(false);
	const PROGRESS: Record<string, Tone> = { setup: 'info', facts_accepted: 'info', setup_cancelled: 'warn', ready: 'ok', ended: 'muted', done: 'merged' };
	const GROUP: Record<string, Tone> = { not_started: 'muted', running: 'info', closed: 'warn', done: 'ok', carried: 'muted' };
	const bar = 'flex h-11 cursor-pointer list-none items-center gap-3 bg-card px-6 hover:bg-muted/40 [&::-webkit-details-marker]:hidden';
	const caption = 'text-[length:var(--type-control)] text-muted-foreground';
	/** The stage bars' tones and words: the setup's interview · facts · plan, a group's plan · build · review · CI. */
	const STAGE_TONES: Record<string, Tone> = { interview: 'info', facts: 'warn', plan: 'ok', group_plan: 'info', build: 'ok', review: 'warn', ci: 'merged' };
	const STAGE_WORDS: Record<string, string> = {
		interview: stateWord('interview'),
		facts: stateWord('facts'),
		plan: stateWord('plan'),
		group_plan: 'Plan',
		build: 'Build',
		review: 'Review',
		ci: 'CI'
	};
	const KIND_WORDS: Record<string, string> = { interview: 'interview', facts: 'facts', plan: 'plan', draft: 'plan', verify: 'verify correction' };
	/** Who decided each of a group's proposals (0: the setup's), by kind: "facts: denied by you, approved by you". */
	function deciders(n: number, kinds: string[]): string[] {
		return kinds.flatMap((kind) => {
			const decided = (got?.proposals ?? []).filter((p) => p.groupN === n && p.kind === kind && p.decision);
			if (!decided.length) return [];
			const by = decided.map((p) => `${p.decision.replaceAll('_', ' ')} by ${p.decidedBy === 'contact' ? 'the point of contact' : 'you'}`);
			return [`${KIND_WORDS[kind]}: ${by.join(', ')}`];
		});
	}
	/** A group's non-zero counts, in words. */
	function counts(c: GoalGroupCounts | undefined): string[] {
		if (!c) return [];
		const n = (k: number, one: string, many: string) => (k ? [`${k} ${k === 1 ? one : many}`] : []);
		return [
			...n(c.planDenials, 'plan denial', 'plan denials'),
			...n(c.failedVerifies, 'failed verify', 'failed verifies'),
			...n(c.verifyCorrections, 'verify correction', 'verify corrections'),
			...(c.important || c.nit || c.preExisting ? [`${c.important} important · ${c.nit} nit · ${c.preExisting} pre-existing`] : [])
		];
	}
	/** A state pill: tag's shape, its colour from the state (tag fixes its own text colour). */
	const pill = 'inline-flex h-[18px] flex-none items-center rounded-[var(--ds-radius)] border border-current/40 px-1.5 font-sans text-[11px] leading-none';
	/** The reason typed for skipping each red test command, by group and command. */
	let skipReason = $state<Record<string, string>>({});
	const finishing: Record<string, string> = { push: "pushing to the goal's PR", ci: 'waiting for CI and the review' };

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
	// Read again when the inbox changes too: the thread the goal waits on is the server's (waitsOnThread).
	$effect(() => {
		if (id && inboxList.threads) void act(async () => {});
	});
	// A group waiting on its PR: GetGoal checks Forgejo, so read again every minute until it merges.
	const waiting = $derived(got?.groups.some((x) => x.state === 'closed' && x.prUrl) ?? false);
	$effect(() => {
		if (!waiting) return;
		const timer = setInterval(() => void act(async () => {}), 60_000);
		return () => clearInterval(timer);
	});

	// A group running: read again every 5 s, so a step's verify (Checking…) and its result show as they happen.
	const working = $derived(got?.groups.some((x) => x.state === 'running') ?? false);
	$effect(() => {
		if (!working) return;
		const timer = setInterval(() => void act(async () => {}), 5_000);
		return () => clearInterval(timer);
	});

	// The inbox thread the goal waits on: the server's rule, the one goal_status uses.
	const asked = $derived(got?.waitsOnThread ? inboxList.threads.find((t) => t.id === got?.waitsOnThread) : undefined);

	// Writes to itsaplan still waiting: read again every 5 s, as the outbox sends them.
	const mirroring = $derived((got?.itsaplan?.waiting ?? 0) > 0);
	$effect(() => {
		if (!mirroring) return;
		const timer = setInterval(() => void act(async () => {}), 5_000);
		return () => clearInterval(timer);
	});

	const g = $derived(got?.goal);
	// The goal's issue's Anvil key, read once per issue (not on each poll): a key, once set, never changes.
	let issueKey = $state('');
	const issueId = $derived(g?.issueId ?? '');
	$effect(() => {
		const id = issueId;
		issueKey = '';
		if (!id) return;
		let gone = false;
		issue
			.getIssue({ id })
			.then((r) => {
				if (!gone) issueKey = r.issue?.key ?? '';
			})
			.catch(() => {});
		return () => {
			gone = true;
		};
	});
	// The group Start goal / Resume goal starts: the first that can start, while none runs.
	const next = $derived(working ? undefined : got?.groups.find((x) => x.state === 'not_started' && !x.locked));
	// Every group's work is in: the goal's open PR (a closed group's) waits for the reader's review.
	const ready = $derived(
		got?.groups.length && got.groups.every((x) => x.state === 'closed' || x.state === 'done' || x.state === 'carried')
			? got.groups.findLast((x) => x.state === 'closed' && x.prOpen)
			: undefined,
	);
	const goalLink = (other: string) => `${resolve('/local/goal')}?id=${encodeURIComponent(other)}`;
	function decision(stage: string, json: string) {
		const j = JSON.parse(json || '{}') as { decision?: string; group?: number };
		if (stage === 'review') return `group ${j.group}`;
		return (j.decision ?? 'not decided').replaceAll('_', ' ');
	}
	/** Group `n`'s plan: its plan session's, once approved in Anvil (or, from before the plan stage, a session's recorded one). */
	function approvedDraft(n: number) {
		const latest = (got?.stages ?? [])
			.filter((s) => s.stage === 'draft')
			.map((s) => ({ s, j: JSON.parse(s.json || '{}') as { decision?: string; proposal?: { group?: number } } }))
			.filter(({ j }) => j.proposal?.group === n)
			.sort((a, b) => b.s.n - a.s.n)[0];
		const d = latest?.j.decision ?? '';
		return latest && (d.startsWith('approved') || d === 'recorded') ? [{ ...latest.s, recorded: d === 'recorded' }] : [];
	}

	async function continueAs(kind: string) {
		await act(async () => {
			const r = await goal.continueGoal({ id, kind });
			showInDock(r.sessionId);
		});
	}

	/** A follow-up from review: its own issue, queued next in this repository, as its own goal and PR. */
	async function followUp() {
		await act(async () => showInDock((await work.followUp({ goalId: id })).sessionId));
	}

	async function startGroup(n: number, kind: string) {
		await act(async () => {
			const r = await goal.startGroup({ goalId: id, n, kind });
			showInDock(r.sessionId);
		});
	}

	// The window of the desktop app ignores browser downloads, so the markdown goes to the clipboard.
	let copied = $state(false);
	async function copyMarkdown() {
		if (!got?.goal) return;
		try {
			await navigator.clipboard.writeText(got.markdown);
			copied = true;
			setTimeout(() => (copied = false), 1500);
		} catch (e) {
			error = e instanceof Error ? e.message : String(e);
		}
	}
</script>

<svelte:head><title>{g?.title ?? 'Goal'} · Anvil</title></svelte:head>

<div class="grid h-full min-h-0 grid-cols-[minmax(0,1fr)] grid-rows-[auto_minmax(0,1fr)]">
	<Toolbar title={g?.title ?? 'Goal'}>
		{#snippet lead()}<a class="whitespace-nowrap font-mono text-[11px] uppercase tracking-[.06em] text-muted-foreground hover:text-foreground" href={resolve('/goals')}>← Goals</a>{/snippet}
		{#if g?.progress === 'ready' || g?.progress === 'done'}
			<button type="button" class={btn()} disabled={busy} title="A New issue session; its saved issue goes next in this repository's work queue" onclick={followUp}>Follow-up</button>
		{/if}
		{#if got && g}<button type="button" class={btn()} onclick={copyMarkdown}>{copied ? 'Copied' : 'Copy as Markdown'}</button>{/if}
	</Toolbar>
	<div class="min-h-0 overflow-y-auto">
		{#if error}<p role="alert" class="px-6 pt-3 text-[var(--ds-danger)]">{error}</p>{/if}
		{#if got && g}
			<!-- Where the goal stands, as pills: its state, folder, issue, the goals it continues or is continued by. -->
			<div class="flex flex-wrap items-center gap-1.5 border-b border-border px-6 py-2.5">
				<span data-testid="goal-state" class="{pill} {toneText(PROGRESS[g.progress])}">{g.progress.replaceAll('_', ' ')}</span>
				<span class="{tag} font-mono" title="Folder">{g.cwd}</span>
				<a class="{tag} group/l min-w-0 hover:bg-accent" href="{resolve('/local/issue')}?id={encodeURIComponent(g.issueId)}" aria-label="Issue: {g.issueTitle}"
					><span class="text-muted-foreground">Issue</span>{#if issueKey}<span class="font-mono text-foreground" data-testid="issue-key">{issueKey}</span>{/if}<span class="truncate text-[var(--ds-brand)] group-hover/l:underline">{g.issueTitle}</span><span class="text-[var(--ds-brand)]" aria-hidden="true">→</span></a
				>
				<!-- eslint-disable-next-line svelte/no-navigation-without-resolve -- goalLink() resolves the route -->
				{#if g.continuesId}<a class="{tag} text-[var(--ds-brand)] hover:bg-accent hover:underline" href={goalLink(g.continuesId)}>← Continues an earlier goal</a>{/if}
				<!-- eslint-disable-next-line svelte/no-navigation-without-resolve -- goalLink() resolves the route -->
				{#if g.continuedById}<a class="{tag} text-[var(--ds-brand)] hover:bg-accent hover:underline" href={goalLink(g.continuedById)}>Continued by a new goal →</a>{/if}
				{#if asked}<a data-testid="goal-waits-on" class="{tag} {toneText('warn')} hover:bg-accent hover:underline" href="{resolve('/inbox')}?thread={encodeURIComponent(asked.id)}">Waits on: {asked.subject}</a>{/if}
				{#if g.sessionId && g.progress === 'setup'}<button type="button" class="{tag} text-[var(--ds-brand)] hover:bg-accent" onclick={() => openSession(g.sessionId)}>Open the setup session</button>{/if}
			</div>
			<!-- Its itsaplan mirror: the issue and the published doc, the writes still waiting, a doc left as a teammate edited it, and teammates' changes. -->
			{#if got.itsaplan}
				{@const m = got.itsaplan}
				<div data-testid="goal-itsaplan" class="flex flex-wrap items-center gap-1.5 border-b border-border px-6 py-2">
					<span class="text-muted-foreground">itsaplan</span>
					<a class="{tag} text-[var(--ds-brand)] hover:bg-accent hover:underline" href="{resolve('/itsaplan/issue')}?id={m.issueId}">{m.key}</a>
					{#if m.docId}<a class="{tag} text-[var(--ds-brand)] hover:bg-accent hover:underline" href="{resolve('/itsaplan/doc')}?project={encodeURIComponent(m.projectRef)}&id={m.docId}">Plan doc</a>{/if}
					{#if m.waiting}<span class="{pill} {toneText('warn')}" title={m.error}>{m.waiting} {m.waiting === 1 ? 'write' : 'writes'} waiting{m.error ? `: ${m.error}` : ''}</span>{/if}
					{#if m.conflict}<span class="{pill} {toneText('warn')}">A teammate edited the doc; Anvil didn't overwrite it</span>{/if}
					{#if m.changed.length}<span class="{pill} {toneText('info')}">Changed in itsaplan: {m.changed.join('; ')}</span>{/if}
				</div>
			{/if}
			{#if got.covers.length}
				<div class="flex flex-wrap items-center gap-2 border-b border-border px-6 py-2" data-testid="covers">
					<span class="text-muted-foreground">Also closes on merge</span>
					{#each got.covers as c (c.id)}
						<a class="{tag} hover:bg-accent hover:underline" href="{resolve('/local/issue')}?id={c.id}" title={c.state}>{c.title}</a>
					{/each}
				</div>
			{/if}
			{#if got.stats?.timeline.length}
				<div class="border-b border-border"><Stats stats={got.stats} tones={statTones} words={statWords} /></div>
			{/if}
			{#if got.setupStats?.timeline.length}
				<div class="flex flex-col gap-1 border-b border-border px-6 py-3" data-testid="setup-stages">
					<span class="font-mono text-[11px] uppercase tracking-[.06em] text-muted-foreground">Setup</span>
					<Stats compact stats={got.setupStats} tones={STAGE_TONES} words={STAGE_WORDS} />
					{#each deciders(0, ['interview', 'facts', 'plan']) as line (line)}<p class="m-0 {caption}">{line}</p>{/each}
				</div>
			{/if}
			{#if g.endedReason || g.progress === 'ready' || g.progress === 'setup_cancelled' || g.progress === 'ended' || g.progress === 'done'}
				<div class="flex flex-col gap-2 border-b border-border px-6 py-3">
					{#if g.endedReason}<p class="m-0">Ended here: {g.endedReason}</p>{/if}
					{#if g.progress === 'ready' || g.progress === 'setup_cancelled'}
						<form
							class="flex flex-col gap-2"
							aria-label="End goal"
							onsubmit={(e) => {
								e.preventDefault();
								void act(() => goal.endGoal({ id, reason }));
							}}
						>
							<Editor bind:value={reason} label="Why it ends here" placeholder="Why the goal ends here. Markdown." height={90} autofocus={false} />
							<button type="submit" class="{btn()} self-start" disabled={busy || !reason.trim()}>End goal here</button>
						</form>
					{/if}
					{#if g.progress === 'ended' || g.progress === 'done'}
						<div class="flex flex-wrap gap-2">
							<button type="button" class={btn('primary')} disabled={busy} onclick={() => continueAs('claude')}>Continue as new goal with Claude Code</button>
							<button type="button" class={btn()} disabled={busy} onclick={() => continueAs('pi')}>Continue with pi</button>
						</div>
					{/if}
				</div>
			{/if}

			{#if ready}
				<div class="border-b border-border px-6 py-3" data-testid="goal-ready">
					<!-- eslint-disable-next-line svelte/no-navigation-without-resolve -- the goal's PR on Forgejo -->
					<p class="m-0">All groups complete: {#if localPr(ready.prUrl)}<a class="text-[var(--ds-brand)] underline" href={prHref(ready.prUrl, resolve('/local/pr'))}>Local PR {prLabel(ready.prUrl)}</a>{:else}<a class="text-[var(--ds-brand)] underline" href={ready.prUrl} target="_blank" rel="noreferrer">PR {prLabel(ready.prUrl)}</a>{/if} is ready for your review.</p>
				</div>
			{/if}
			{#if next}
				<!-- The goal starts (or resumes) at its next group; each group that closes starts the next in the same session. -->
				<div class="flex flex-wrap gap-2 border-b border-border px-6 py-3" data-testid="goal-start">
					{#if got.groups.every((x) => x.state === 'not_started')}
						<button type="button" class={btn('primary')} disabled={busy} onclick={() => startGroup(next.n, 'claude')}>Start goal with Claude Code</button>
						<button type="button" class={btn()} disabled={busy} onclick={() => startGroup(next.n, 'pi')}>Start with pi</button>
					{:else}
						<button type="button" class={btn('primary')} disabled={busy} onclick={() => startGroup(next.n, 'claude')}>Resume goal with Claude Code</button>
						<button type="button" class={btn()} disabled={busy} onclick={() => startGroup(next.n, 'pi')}>Resume with pi</button>
					{/if}
				</div>
			{/if}
			{#if got.groups.length}
				<div aria-label="Groups" role="group">
					{#each got.groups as x (x.n)}
						<!-- A group folds to its bar; finished ones start folded. Its actions stay on the bar. -->
						<details class="group/g border-b border-border/50" open={x.state !== 'done' && x.state !== 'carried'} data-testid="group">
							<summary class="{bar} sticky top-0 z-10">
								<svg class="size-3.5 flex-none -rotate-90 text-muted-foreground group-open/g:rotate-0" viewBox="0 0 16 16" fill="none" stroke="currentColor" stroke-width="1.5" aria-hidden="true"><path d="m4 6 4 4 4-4" /></svg>
								<h3 class="m-0 min-w-0 flex-1 truncate text-[15px] font-semibold"><span class="font-mono text-muted-foreground">{String(x.n).padStart(2, '0')}</span> {x.title}</h3>
								<span class="{pill} {toneText(GROUP[x.state])}">{x.state.replaceAll('_', ' ')}</span>
								<!-- eslint-disable-next-line svelte/no-navigation-without-resolve -- the group's PR on Forgejo -->
								{#if x.prUrl && localPr(x.prUrl)}<a class="{tag} hover:bg-accent" href={prHref(x.prUrl, resolve('/local/pr'))}>Local PR {prLabel(x.prUrl)}</a>{:else if x.prUrl}<a class="{tag} hover:bg-accent" href={x.prUrl} target="_blank" rel="noreferrer">PR ↗</a>{/if}
								<span class="flex flex-none items-center gap-2" data-testid="group-action">
									{#if x.state === 'running' && x.sessionId}
										<button type="button" class={btn('primary')} onclick={() => openSession(x.sessionId)}>Open session</button>
									{/if}
									<!-- Any group not done yet: its work landed elsewhere, or it isn't needed. A closed group on an open PR
									     is done by that PR's merge, so it has nothing to click. -->
									{#if x.state !== 'done' && x.state !== 'carried' && !(x.state === 'closed' && x.prOpen)}
										<button type="button" class={btn()} disabled={busy} onclick={() => act(() => goal.groupDone({ goalId: id, n: x.n }))}>Group done</button>
									{/if}
								</span>
							</summary>
							<div class="flex flex-col gap-2 px-6 py-3">
								{#if x.stats?.timeline.length}
									<div class="flex flex-col gap-1" data-testid="group-stages">
										<Stats compact stats={x.stats} tones={STAGE_TONES} words={STAGE_WORDS} />
										{#if counts(x.counts).length}<p class="m-0 {caption}" data-testid="stage-counts">{counts(x.counts).join(' · ')}</p>{/if}
										{#each deciders(x.n, ['draft', 'verify']) as line (line)}<p class="m-0 {caption}">{line}</p>{/each}
									</div>
								{/if}
								{#if x.state === 'closed'}
									{#if x.prUrl && !x.prOpen}
										<p class="m-0 text-[length:var(--type-control)] text-[var(--ds-warning)]">Its PR was closed without a merge: Group done ends the group.</p>
									{:else if x.prUrl}
										<p class="m-0 {caption}">Its commits are on the goal's PR, waiting for your merge (checked every minute){ready ? '.' : '. The next group starts in the goal\'s session, on the same branch.'}</p>
									{:else}
										<p class="m-0 text-[length:var(--type-control)] text-[var(--ds-warning)]">Nothing is merged: the next group starts on this group's branch.</p>
									{/if}
								{:else if x.state === 'not_started' && x.locked}
									<p class="m-0 {caption}">{x.locked}</p>
								{/if}
								{#if x.summary}<p class="m-0 text-[length:var(--type-control)] whitespace-pre-line text-muted-foreground">{x.summary}</p>{/if}
								<GroupSteps goalId={id} steps={x.steps} running={x.state === 'running'} verifying={x.verifying} ontick={() => act(async () => {})} />
								{#each approvedDraft(x.n) as approved (approved.n)}
									<details class="border-y border-border/50" data-testid="approved-draft">
										<summary class="cursor-pointer py-1.5 text-[length:var(--type-control)]">{approved.recorded ? 'Group plan' : 'Approved plan'}</summary>
										<div {@attach fences} class="anvil-markdown pb-2">
											<!-- eslint-disable-next-line svelte/no-at-html-tags -- rendered and sanitized on the server (anvil_core::markdown) -->
											{@html approved.html}
										</div>
									</details>
								{/each}
								{#if x.finishing}
									<p class="m-0 text-[length:var(--type-control)]" role="status">finish_group: {finishing[x.finishing] ?? x.finishing}…</p>
								{:else if x.finished && x.state === 'running'}
									<p class="m-0 text-[length:var(--type-control)]" data-testid="finished">finish_group passed, but its close refused (the session says why): fix it, then Close.</p>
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
										<div class="flex min-w-0 flex-1 flex-col gap-1">
											<span class={fieldLabel}><code>{command}</code> fails on the base too. Why may it be skipped?</span>
											<Editor bind:value={() => skipReason[`${x.n} ${command}`] ?? '', (v) => (skipReason[`${x.n} ${command}`] = v)} label="Why {command} may be skipped" height={70} autofocus={false} />
										</div>
										<button type="submit" class={btn()} disabled={busy || !skipReason[`${x.n} ${command}`]?.trim()}>Skip</button>
									</form>
								{/each}
								{#each x.skips as skip (skip)}
									<p class="m-0 {caption}">Skipped: {skip}</p>
								{/each}
								{#if x.notes}<p class="m-0 text-[length:var(--type-control)]">Notes: {x.notes}</p>{/if}
								{#if x.patchPath}<p class="m-0 {caption}">Unsaved work saved as {x.patchPath}</p>{/if}
								{#each got.deviations.filter((d) => d.groupN === x.n) as d (d.createdMs)}
									<p class="m-0 text-[length:var(--type-control)]">Deviation: {d.text}</p>
								{/each}
								{#if got.history.some((h) => h.groupN === x.n)}
									<ul class="m-0 pl-0 list-none text-[length:var(--type-control)]" data-testid="group-history" aria-label="Group {x.n}'s PR history">
										{#each got.history.filter((h) => h.groupN === x.n) as h, i (i)}
											<li><span class="text-muted-foreground">{new Date(Number(h.atMs)).toLocaleString()}</span> {h.text}</li>
										{/each}
									</ul>
								{/if}
							</div>
						</details>
					{/each}
				</div>
			{/if}

			<section aria-label="Corrections" class="border-b border-border/50">
				<div class={bar}>
					<h2 class="m-0 min-w-0 flex-1 text-[15px] font-semibold">Corrections <span class="font-mono text-[12px] text-muted-foreground">{got.corrections.length}</span></h2>
					{#if !adding}<button type="button" class={btn()} onclick={() => (adding = true)}>+ Correction</button>{/if}
				</div>
				{#if got.corrections.length || adding}
					<div class="flex flex-col gap-3 px-6 py-3">
						{#if got.corrections.length}
							<ul class="m-0 flex list-none flex-col gap-1 pl-0 text-[length:var(--type-control)]">
								{#each got.corrections as c (c.createdMs)}
									<li data-testid="correction">
										<span class="text-muted-foreground">{new Date(Number(c.createdMs)).toLocaleDateString()}:</span>
										<div {@attach fences} class="anvil-markdown">
											<!-- eslint-disable-next-line svelte/no-at-html-tags -- rendered and sanitized on the server (anvil_core::markdown) -->
											{@html c.html}
										</div>
										{#if c.replaces}<span class="text-muted-foreground">(replaces “{c.replaces}”)</span>{/if}
										{#if c.accepted}
											<span class="text-muted-foreground">· Accepted: review sessions check this wording.</span>
										{:else if c.issueId && c.replaces}
											<button type="button" class={btn('ghost')} disabled={busy} onclick={() => act(() => goal.acceptCorrection({ goalId: id, issueId: c.issueId }))}>Accept</button>
										{/if}
									</li>
								{/each}
							</ul>
						{/if}
						{#if adding}
							<form
								class="flex flex-col gap-2"
								onsubmit={(e) => {
									e.preventDefault();
									void act(() => goal.addCorrection({ id, text: correction, replaces })).then(() => {
										if (error) return;
										correction = replaces = '';
										adding = false;
									});
								}}
							>
								<Editor bind:value={correction} label="Correction" placeholder="What the plan gets wrong, and what is right instead. Markdown." />
								<div class="flex flex-col gap-1">
									<span class={fieldLabel}>The plan's wording it replaces (optional)</span>
									<Editor bind:value={replaces} label="The plan's wording it replaces" height={70} autofocus={false} />
								</div>
								<div class="flex gap-2">
									<button type="submit" class={btn('primary')} disabled={busy || !correction.trim()}>Add correction</button>
									<button type="button" class={btn('ghost')} onclick={() => ((adding = false), (correction = replaces = ''))}>Cancel</button>
								</div>
							</form>
						{/if}
					</div>
				{/if}
			</section>

			{#each got.stages as s (`${s.stage}/${s.n}`)}
				<details class="group/s border-b border-border/50" data-testid="stage">
					<summary class={bar}>
						<svg class="size-3.5 flex-none -rotate-90 text-muted-foreground group-open/s:rotate-0" viewBox="0 0 16 16" fill="none" stroke="currentColor" stroke-width="1.5" aria-hidden="true"><path d="m4 6 4 4 4-4" /></svg>
						<span class="min-w-0 flex-1 truncate text-[15px] font-semibold text-foreground/70">{s.stage === 'review' ? 'checkpoint' : s.stage} {s.n}</span>
						<span class={tag}>{decision(s.stage, s.json)}</span>
					</summary>
					<div {@attach fences} class="anvil-markdown px-6 py-3">
						<!-- eslint-disable-next-line svelte/no-at-html-tags -- rendered and sanitized on the server (anvil_core::markdown) -->
						{@html s.html}
					</div>
				</details>
			{/each}
		{/if}
	</div>
</div>
