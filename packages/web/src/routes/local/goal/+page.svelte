<!--
	One goal (goals/group-sessions): its state and links, Start goal (Resume goal once a group has run) for its next
	group while none runs, its groups with their steps (Open session or why it is locked, and Group done for any group
	not done and not waiting on an open PR; Anvil decides), "All groups complete" with the PR once every group is in, what its finish_group or the final gate runs, your corrections, End goal here and Continue as new goal, and each stage
	(interview, facts, plan, a group's plan and its checkpoint: commits, CI, review and verdicts; the final gate) as markdown. Copy as Markdown copies the
	whole goal.
-->
<script lang="ts">
	import Title from '#lib/Title.svelte';
	import { untrack } from 'svelte';
	import { page } from '$app/state';
	import { resolve } from '$app/paths';
	import { localPr, prHref, prLabel } from '#lib/prLinks.ts';
	import { kindLabel, openSession, reviewWaitsFor, sessionName, sessions, showInDock } from '#lib/terminals.svelte.ts';
	import { proposals } from '#lib/issues.svelte.ts';
	import { inboxList } from '#lib/inbox.svelte.ts';
	import { ConnectError } from '@connectrpc/connect';
	import { fences } from '#lib/diagrams/fences.ts';
	import { goal, issue, work } from '#lib/api.ts';
	import Challenges from '#lib/Challenges.svelte';
	import GroupSteps from '#lib/GroupSteps.svelte';
	import SessionPanels from '#lib/SessionPanels.svelte';
	import PiModel from '#lib/PiModel.svelte';
	import Stats from '#lib/Stats.svelte';
	import { GOAL_TONES, goalWords } from '#lib/board.ts';
	import { PRS } from '#lib/goalPrs.ts';
	import { STAGE_TONES, STAGE_WORDS } from '#lib/goalStages.ts';
	import { stallLabel } from '#lib/stall.ts';
	import { finishingText } from '#lib/finishing.ts';
	import { btn, Copyable, EmptyState, fieldLabel, IconButton, PanelSection, pill, PRTabs, SegmentedControl, SplitButton, tag, toneText, toolbar, toolbarSpacer, type Tone } from '@anvil/design-system';
	import BackLink from '#lib/BackLink.svelte';
	import Editor from '#lib/Editor.svelte';
	import { assistant, mode } from '#lib/mode.svelte.ts';
	import { Mode } from '../../../client/anvil/v1/settings_pb.ts';
	import { GoalPrs, GoalSetupBy, type GetGoalResponse, type GoalGroupCounts } from '../../../client/anvil/v1/goal_pb.ts';

	const id = $derived(page.url.searchParams.get('id') ?? '');
	let got = $state<GetGoalResponse>();
	const waitsFor = $derived(reviewWaitsFor(id));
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
	const GROUP: Record<string, Tone> = { not_started: 'muted', running: 'info', closed: 'warn', done: 'ok', carried: 'muted' };
	const propLabel = 'text-[13px] text-muted-foreground';
	const propRow = 'grid min-h-8 grid-cols-[76px_minmax(0,1fr)] items-center gap-x-3 text-[13px]';
	/** The next-step card's rows: the words on the left, one action on the right; narrow, the action wraps under, whole. */
	const nextRow = 'flex flex-wrap items-center gap-x-6 gap-y-3 py-3.5';
	const nextWords = 'flex min-w-0 flex-1 basis-60 flex-col gap-0.5';
	/** Below the next step: Progress (the groups, one shown at a time) or Decisions (the record, one kind at a time). */
	let tab = $state('progress');
	/** The group the reader picked; until then the running one, else the next to start, else the last closed, else the last. */
	let chosen = $state<number>();
	const pickedN = $derived(
		chosen ??
			(got?.groups.find((x) => x.state === 'running') ??
				got?.groups.find((x) => x.state === 'not_started') ??
				got?.groups.findLast((x) => x.state === 'closed') ??
				got?.groups.at(-1))?.n
	);
	const picked = $derived(got?.groups.find((x) => x.n === pickedN));
	/** The picked group's summary, whole. */
	let more = $state(false);
	const KINDS: Record<string, string> = { interview: 'Interview', facts: 'Facts', council: 'Council', plan: 'Plan', groups: 'Groups', draft: 'Group plans', review: 'Checkpoints', final: 'Final gate' };
	/** The record's kinds, in the order they first happened, then Corrections. */
	const kinds = $derived([...new Set((got?.stages ?? []).map((s) => s.stage))]);
	let kind = $state('');
	const shownKind = $derived(kind || kinds[0] || 'corrections');
	const kindItems = $derived([
		...kinds.map((k) => ({ id: k, label: `${KINDS[k] ?? k} ${(got?.stages ?? []).filter((s) => s.stage === k).length}` })),
		{ id: 'corrections', label: `Corrections ${got?.corrections.length ?? 0}` }
	]);
	/** Each kind's versions (plan 1 denied, plan 2 approved…); the latest shows until the reader picks another. */
	let version = $state<Record<string, number>>({});
	const versions = $derived((got?.stages ?? []).filter((s) => s.stage === shownKind));
	const shownStage = $derived(versions[version[shownKind] ?? versions.length - 1]);
	function versionLabel(stage: string, n: number, json: string) {
		const j = JSON.parse(json || '{}') as { group?: number; proposal?: { group?: number } };
		if (stage === 'review') return `Group ${j.group}`;
		if (stage === 'draft') return `Group ${j.proposal?.group} · ${n}`;
		return String(n);
	}
	/** End goal here… opens its form. */
	let ending = $state(false);
	const caption = 'text-[length:var(--type-control)] text-muted-foreground';
	const KIND_WORDS: Record<string, string> = { interview: 'interview', facts: 'facts', plan: 'plan', draft: 'plan', verify: 'verify correction' };
	/** Who decided each of a group's proposals (0: the setup's), by kind: "facts: denied by you, approved by you". */
	function deciders(n: number, kinds: string[]): string[] {
		return kinds.flatMap((kind) => {
			const decided = (got?.proposals ?? []).filter((p) => p.groupN === n && p.kind === kind && p.decision);
			if (!decided.length) return [];
			const by = decided.map((p) => `${p.decision.replaceAll('_', ' ')} by ${p.decidedBy === 'contact' ? 'the point of contact' : p.decidedBy === 'anvil' ? 'Anvil' : 'you'}`);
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
	/** The last pull request's final gate as last kept (crates/server/src/local/goals/gate.rs), once its first call found
	 * something or passed. One kept without its `group` is the goal's only one. */
	type Gate = { group?: number; passed?: string; described?: string };
	const lastClosed = $derived(got?.groups.findLast((x) => x.state === 'closed')?.n);
	const gate = $derived(
		(got?.stages ?? [])
			.filter((s) => s.stage === 'final')
			.map((s) => JSON.parse(s.json || '{}') as Gate)
			.findLast((j) => (j.group ?? lastClosed) === lastClosed) ?? {}
	);

	/** Why the last read failed, until one answers; `error` is an action's. */
	let unread = $state('');
	/** The goal whose merge check runs; '' when none does. */
	let checking = $state('');
	let asks = 0;
	let shown = 0;
	/** The goal as Anvil's database has it: waits for no forge. An answer for a goal the page left, or older than the one
	 * it shows, is dropped. */
	async function read() {
		const at = id;
		const n = ++asks;
		try {
			const r = await goal.getGoal({ id: at });
			if (at !== id || n < shown) return;
			shown = n;
			got = r;
			unread = '';
		} catch (e) {
			if (at === id) unread = ConnectError.from(e).rawMessage;
		}
	}
	/** Asks the forge whether its pull requests merged, however long that takes, then reads the goal again. */
	async function check() {
		const at = id;
		if (checking === at) return;
		checking = at;
		// A check that failed changed nothing; the next one asks again.
		await goal.checkGoalMerges({ id: at }).catch(() => {});
		if (checking === at) checking = '';
		if (at === id) await read();
	}
	async function act(work: () => Promise<unknown>) {
		busy = true;
		error = '';
		try {
			await work();
		} catch (e) {
			error = ConnectError.from(e).rawMessage;
		}
		// After a refusal too: the page may be out of date (its session came back, say).
		await read();
		busy = false;
	}
	$effect(() => {
		if (!id) return;
		got = undefined;
		error = unread = '';
		untrack(() => void check());
	});
	// Read again when the inbox changes too: the thread the goal waits on is the server's (waitsOnThread).
	$effect(() => {
		if (id && inboxList.threads) void read();
	});
	// A group waiting on its PR: ask its forge again every minute until it merges.
	const waiting = $derived(got?.groups.some((x) => x.state === 'closed' && x.prUrl) ?? false);
	$effect(() => {
		if (!waiting) return;
		const timer = setInterval(() => void check(), 60_000);
		return () => clearInterval(timer);
	});

	/** What End goal keeps: the groups that merged, and the pull requests still open (groups can share one). */
	const merged = $derived((got?.groups ?? []).filter((x) => x.state === 'done' && x.doneBy === 'merge'));
	const openPrs = $derived([...new Set((got?.groups ?? []).filter((x) => x.prOpen && x.prUrl && x.state !== 'done').map((x) => x.prUrl))]);

	const working = $derived(got?.groups.some((x) => x.state === 'running') ?? false);

	// The inbox thread the goal waits on: the server's rule, the one goal_status uses.
	const asked = $derived(got?.waitsOnThread ? inboxList.threads.find((t) => t.id === got?.waitsOnThread) : undefined);

	const g = $derived(got?.goal);
	/** Set up by the repository session: no work session has a card beside it, so the waiting one is decided here. */
	const byRepository = $derived(g?.progress === 'setup' && g.setupBy === GoalSetupBy.REPOSITORY);
	const card = $derived(byRepository ? proposals.list.find((p) => p.goalId === id) : undefined);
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
	// The group Start goal / Resume goal starts, as Anvil pushes it (the session's header offers the same one).
	const start = $derived(sessions.starts.find((x) => x.goalId === id));
	const next = $derived(got?.groups.find((x) => x.n === start?.n));
	// Every group's work is in: the goal's open PR (a closed group's) waits for the reader's review.
	const ready = $derived(
		got?.groups.length && got.groups.every((x) => x.state === 'closed' || x.state === 'done' || x.state === 'carried')
			? got.groups.findLast((x) => x.state === 'closed' && x.prOpen)
			: undefined,
	);
	// A group running, or the final gate after the last one: read again every 5 s, so a step's verify (Checking…), what
	// the gate runs and their results show as they happen.
	const moving = $derived(working || (got?.groups.some((x) => x.finishing) ?? false) || (!!ready && !gate.described));
	$effect(() => {
		if (!moving) return;
		const timer = setInterval(() => void read(), 5_000);
		return () => clearInterval(timer);
	});
	const goalLink = (other: string) => `${resolve('/local/goal')}?id=${encodeURIComponent(other)}`;
	/** The session that proposed a version, while Anvil still lists it. */
	const proposedBy = (json: string) => {
		const { session } = JSON.parse(json || '{}') as { session?: string };
		return sessions.list.find((x) => x.id === session);
	};
	/** Talked through: the repository session that proposed last, where the reader talks with it. */
	const talksWith = $derived(
		byRepository && g?.state === 'talking_it_through' ? proposedBy((got?.stages ?? []).findLast((s) => ['interview', 'facts', 'plan'].includes(s.stage))?.json ?? '') : undefined
	);
	function decision(stage: string, json: string) {
		const j = JSON.parse(json || '{}') as { decision?: string; group?: number; passed?: string };
		if (stage === 'review') return `group ${j.group}`;
		// The council reports; no one decides it.
		if (stage === 'council') return 'report';
		// Read from the approved plan: nothing left to decide.
		if (stage === 'groups') return 'from the plan';
		if (stage === 'final') return j.passed ? 'passed' : 'open';
		return (j.decision ?? 'not decided').replaceAll('_', ' ');
	}
	/** What a stage holds as a list, drawn as cards; any other stage shows its markdown. */
	type Listed = {
		proposal?: { facts?: { id: string; text: string; test?: string }[] };
		challenges?: { id: string; text: string; resolution: string }[] | null;
		groups?: { n: number; title: string; facts: string[]; steps: unknown[] }[];
	};
	function listOf(stage: string, json: string) {
		const j = JSON.parse(json || '{}') as Listed;
		return {
			facts: (stage === 'facts' && j.proposal?.facts) || [],
			challenges: (stage === 'council' && j.challenges) || [],
			groups: (stage === 'groups' && j.groups) || []
		};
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

	// The CLI and model of a session Start or Continue makes, for this goal (`id`): until the reader picks, the goal's
	// own CLI, and at Start its own model.
	let picks = $state<{ id: string; cli?: 'claude' | 'pi'; model?: string }>({ id: '' });
	const pick = $derived(picks.id === id ? picks : { id });
	const cli = $derived(pick.cli ?? (got?.goal?.kind === 'pi' ? 'pi' : 'claude'));
	const cliItems = $derived([
		{ caption: 'CLI' },
		...(['claude', 'pi'] as const).map((k) => ({ label: kindLabel(k), hint: cli === k ? '✓' : undefined, onselect: () => (picks = { ...pick, cli: k }) }))
	]);
	const startModel = $derived(pick.model ?? (got?.goal?.kind === 'pi' ? got.goal.model : ''));
	const pickModel = (model: string) => (picks = { ...pick, model });
	/** The CLI a start goes to while the goal's work session is live. */
	const liveCli = $derived(sessions.list.find((s) => s.id === got?.goal?.sessionId)?.kind ?? got?.goal?.kind ?? '');

	async function continueGoal() {
		await act(async () => {
			const r = await goal.continueGoal({ id, kind: cli, model: cli === 'pi' ? (pick.model ?? '') : '' });
			showInDock(r.sessionId);
		});
	}

	/** A follow-up from review: its own issue, queued next in this repository, as its own goal and PR. */
	async function followUp() {
		await act(async () => showInDock((await work.followUp({ goalId: id })).sessionId));
	}

	/** Starts group `n`: on the picked CLI and model when Anvil makes a session for it, else in the goal's live one. */
	async function startGroup(n: number) {
		await act(async () => {
			const starts = got?.goal?.startsSession;
			const r = await goal.startGroup({ goalId: id, n, kind: starts ? cli : liveCli, model: starts && cli === 'pi' ? startModel : undefined });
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

<Title page={g?.title ?? 'Goal'} />

{#if assistant()}
<div class="grid h-full min-h-0 grid-cols-[minmax(0,1fr)] grid-rows-[auto_minmax(0,1fr)]">
	<!-- A breadcrumb bar, as on the issue page: the title is the page's own heading, below; the goal's actions at its right. -->
	<div class={toolbar}>
		<BackLink list="/goals" />
		{#if issueKey}<span class="text-muted-foreground" aria-hidden="true">/</span><span class="font-mono text-[13px]">{issueKey}</span>{/if}
		<span class={toolbarSpacer}></span>
		{#if waiting && checking === id}<span role="status" class="text-[13px] text-muted-foreground">Checking its pull requests…</span>{/if}
		{#if g?.progress === 'ready' || g?.progress === 'done'}
			<button type="button" class={btn('ghost')} disabled={busy} title="A New issue session; its saved issue goes next in this repository's work queue" onclick={followUp}>Follow-up</button>
		{/if}
		{#if got && g}<div class="-mr-1 flex"><IconButton icon="copy" label={copied ? 'Copied' : 'Copy as Markdown'} onclick={copyMarkdown} /></div>{/if}
	</div>
	<div class="@container min-h-0 overflow-y-auto">
		{#if error || unread}<p role="alert" class="px-10 pt-3 text-[var(--ds-danger)]">{error || unread}</p>{/if}
		{#if got && g}
			<!-- The issue page's shape: the goal and its next step, the properties beside them, then its groups and record;
			     narrower (a terminal docked beside the page), one column in that order. -->
			<div class="grid min-h-full grid-cols-1 @3xl:grid-cols-[minmax(0,1fr)_340px] @3xl:grid-rows-[auto_1fr]">
				<div class="min-w-0 px-6 pt-8 pb-9 @3xl:col-start-1 @3xl:row-start-1 @3xl:px-10">
					<div class="mx-auto flex max-w-[1200px] flex-col gap-5">
						<h1 class="m-0 text-[24px] font-semibold leading-tight tracking-[-.01em]">{g.title}</h1>
						<!-- The one thing to do next, when there is one: what is happening on the left, its one action on the right
						     (a split button: Claude Code, pi in its menu); narrow, the action goes under the words, whole. -->
						{#if asked || (g.sessionId && g.progress === 'setup') || byRepository || got.waitingPrs.length || ready || next || g.endedReason || g.progress === 'ended' || g.progress === 'done'}
							<div class="flex flex-col divide-y divide-border rounded-lg border border-border bg-card px-4">
								{#if asked}
									<div class={nextRow}><div class={nextWords}><span class="text-[12px] text-muted-foreground">Waits on</span><a data-testid="goal-waits-on" class="text-[15px] {toneText('warn')} hover:underline" href="{resolve('/inbox')}?thread={encodeURIComponent(asked.id)}">{asked.subject}</a></div></div>
								{/if}
								{#if g.sessionId && g.progress === 'setup'}
									<div class={nextRow}>
										<div class={nextWords}>
											<span class="text-[12px] text-muted-foreground">Setting up</span><span class="text-[15px]">{g.state === 'talking_it_through' ? 'You are talking it through in its terminal: it proposes again once you say to go on.' : 'Its interview, facts and plan.'}</span>
											{#if g.stallSinceMs}<p class="m-0 text-[13px]" data-testid="goal-stall" role="status">{stallLabel(false, g.stallSinceMs)}</p>{/if}
										</div>
										<button type="button" class={btn('primary')} onclick={() => openSession(g.sessionId)}>Open the setup session</button>
									</div>
								{/if}
								{#if byRepository}
									<div class={nextRow} data-testid="goal-set-up-here">
										<div class={nextWords}><span class="text-[12px] text-muted-foreground">Setting up in the repository session</span><span class="text-[15px]">{card ? `Waiting on you: the ${card.kind}, below.` : g.state === 'talking_it_through' ? 'You are talking it through in the repository session: it proposes again once you say to go on.' : 'Nothing waits for you.'}</span></div>
										{#if card || talksWith}<button type="button" class={btn()} onclick={() => openSession(card?.sessionId ?? talksWith!.id)}>Open the repository session</button>{/if}
									</div>
								{/if}
								{#if got.waitingPrs.length}
									<div class={nextRow}>
										<div class={nextWords}><span class="text-[12px] text-muted-foreground">Waiting for their merge, oldest first</span>
											<p class="m-0 flex flex-wrap gap-x-3 text-[15px]" data-testid="goal-waiting-prs">{#each got.waitingPrs as url (url)}<!-- eslint-disable-next-line svelte/no-navigation-without-resolve -- the goal's PR on Forgejo -->
												<a class="text-[var(--ds-brand)] underline" href={localPr(url) ? prHref(url, resolve('/local/pr')) : url} target={localPr(url) ? undefined : '_blank'} rel="noreferrer">{localPr(url) ? 'Local PR' : 'PR'} {prLabel(url)}</a>{/each}</p>
										</div>
									</div>
								{/if}
								{#if ready}
									<div class={nextRow}>
										<div class={nextWords}><span class="text-[12px] text-muted-foreground">{gate.described ? 'Ready for review' : 'Final gate'}</span>
											<!-- eslint-disable-next-line svelte/no-navigation-without-resolve -- the goal's PR on Forgejo -->
											<p class="m-0 text-[15px]" data-testid="goal-ready">All groups complete: {#if localPr(ready.prUrl)}<a class="text-[var(--ds-brand)] underline" href={prHref(ready.prUrl, resolve('/local/pr'))}>Local PR {prLabel(ready.prUrl)}</a>{:else}<a class="text-[var(--ds-brand)] underline" href={ready.prUrl} target="_blank" rel="noreferrer">PR {prLabel(ready.prUrl)}</a>{/if}{gate.described ? ' is ready for your review.' : gate.passed ? " passed the final gate; its description comes next." : ' goes through the final gate next, in the goal\'s session.'}</p>
											{#if g.stallSinceMs}<p class="m-0 text-[13px]" data-testid="goal-stall" role="status">{stallLabel(false, g.stallSinceMs)}</p>{/if}
										</div>
									</div>
								{/if}
								{#if next}
									<!-- The goal starts (or resumes) at its next group; each group that closes starts the next in the same session. -->
									{@const verb = start?.state === 'not_started' ? 'Start' : 'Resume'}
									<div class={nextRow} data-testid="goal-start">
										<div class={nextWords}><span class="text-[12px] text-muted-foreground">Next · group {next.n} of {got.groups.length}</span><span class="text-[15px]">{next.title}</span></div>
										{#if g.startsSession}
											{#if cli === 'pi'}<PiModel bind:value={() => startModel, pickModel} disabled={busy} />{/if}
											<SplitButton label="{verb} goal with {kindLabel(cli)}" items={cliItems} disabled={busy} onclick={() => startGroup(next.n)} />
										{:else}
											<button type="button" class={btn('primary')} disabled={busy} title="Goes on in the goal's work session" onclick={() => startGroup(next.n)}>{verb} goal with {kindLabel(liveCli)}</button>
										{/if}
									</div>
								{/if}
								{#if g.endedReason || g.progress === 'ended' || g.progress === 'done'}
									<div class={nextRow}>
										<div class={nextWords}><span class="text-[12px] text-muted-foreground">{g.progress === 'done' ? 'Done' : 'Ended here'}</span><span class="text-[15px]">{g.endedReason || 'Every group is in.'}</span></div>
										{#if g.progress === 'ended' || g.progress === 'done'}
											{#if cli === 'pi'}<PiModel bind:value={() => pick.model ?? '', pickModel} disabled={busy} />{/if}
											<SplitButton label="Continue as new goal with {kindLabel(cli)}" items={cliItems} disabled={busy} onclick={continueGoal} />
										{/if}
									</div>
								{/if}
							</div>
						{/if}
						{#if card}<div class="flex h-[75vh] flex-col" data-testid="goal-card"><SessionPanels id={card.sessionId} fill /></div>{/if}
					</div>
				</div>

				<aside aria-label="Properties" class="flex flex-col gap-6 border-y border-border px-5 py-5 @3xl:col-start-2 @3xl:row-span-2 @3xl:row-start-1 @3xl:border-y-0 @3xl:border-l">
					<PanelSection title="Properties" id="goal.properties">
						<div class="flex flex-col">
							<div class={propRow}><span class={propLabel}>State</span><span><span data-testid="goal-state" class={pill(GOAL_TONES[g.state])}>{goalWords(g.state)}</span></span></div>
							<div class={propRow}>
								<span class={propLabel}>Issue</span>
								<a class="group/l flex min-w-0 items-baseline gap-1.5 py-1" href="{resolve('/local/issue')}?id={encodeURIComponent(g.issueId)}" aria-label="Issue: {g.issueTitle}"
									>{#if issueKey}<span class="font-mono text-[12px] text-muted-foreground" data-testid="issue-key">{issueKey}</span>{/if}<span class="line-clamp-2 group-hover/l:underline">{g.issueTitle}</span></a
								>
							</div>
							<div class={propRow}><span class={propLabel}>Folder</span><span class="min-w-0 truncate font-mono text-[12px]" title={g.cwd}>{g.cwd}</span></div>
							{#if got.groups.length > 1}
								<div class="{propRow} gap-y-1.5" data-testid="goal-prs">
									<span class={propLabel}>PRs</span>
									{#if g.progress === 'ready' && got.groups.some((x) => x.state === 'not_started')}
										<!-- A change reaches the groups not started; the others keep the PR they have. -->
										<!-- Under its label: beside it, the panel is too narrow for both choices. -->
										<span class="col-span-2 justify-self-start"><SegmentedControl label="Pull requests" items={PRS.map((p) => ({ ...p, disabled: busy, title: 'Applies from the next group not started' }))} value={String(g.prs)} onchange={(to: string) => act(() => goal.setGoalPrs({ goalId: id, prs: Number(to) }))} /></span>
									{:else}
										<span>{PRS.find((p) => p.id === String(g.prs))?.label}</span>
									{/if}
								</div>
							{/if}
							<!-- eslint-disable-next-line svelte/no-navigation-without-resolve -- goalLink() resolves the route -->
							{#if g.continuesId}<div class={propRow}><span class={propLabel}>Continues</span><a class="hover:underline" href={goalLink(g.continuesId)}>← Continues an earlier goal</a></div>{/if}
							<!-- eslint-disable-next-line svelte/no-navigation-without-resolve -- goalLink() resolves the route -->
							{#if g.continuedById}<div class={propRow}><span class={propLabel}>Continued</span><a class="hover:underline" href={goalLink(g.continuedById)}>Continued by a new goal →</a></div>{/if}
						</div>
					</PanelSection>
					{#if got.covers.length}
						<PanelSection title="Also closes on merge" id="goal.covers" count={got.covers.length}>
							<ul class="m-0 flex list-none flex-col gap-1 pl-0 text-[13px]" data-testid="covers">
								{#each got.covers as c (c.id)}
									<li><a class="hover:underline" href="{resolve('/local/issue')}?id={c.id}" title={c.state}>{c.title}</a></li>
								{/each}
							</ul>
						</PanelSection>
					{/if}
					{#if got.stats?.timeline.length}
						<section aria-label="Stats" class="-mx-6 -my-2"><Stats stats={got.stats} tones={statTones} words={statWords} /></section>
					{/if}
					{#if got.setupStats?.timeline.length}
						<PanelSection title="Setup" id="goal.setup">
							<div class="flex flex-col gap-1" data-testid="setup-stages">
								<Stats compact stats={got.setupStats} tones={STAGE_TONES} words={STAGE_WORDS} />
								{#each deciders(0, ['interview', 'facts', 'plan']) as line (line)}<p class="m-0 {caption}">{line}</p>{/each}
							</div>
						</PanelSection>
					{/if}
					{#if g.progress === 'ready' || g.progress === 'setup_cancelled' || byRepository}
						<div class="flex flex-col gap-2">
							<button type="button" class="{btn('ghost')} self-start" aria-pressed={ending} onclick={() => ((ending = !ending), (reason = ''))}>End goal here…</button>
							{#if ending}
								<form
									class="flex flex-col gap-2"
									aria-label="End goal"
									onsubmit={(e) => {
										e.preventDefault();
										void act(() => goal.endGoal({ id, reason }));
									}}
								>
									{#if merged.length || openPrs.length}
										<div class="flex flex-col gap-1 text-[13px]" data-testid="end-keeps">
											{#if merged.length}
												<p class="m-0">Merged already, and staying on the default branch:</p>
												<ul class="m-0 list-disc pl-5">{#each merged as x (x.n)}<li>Group {x.n}: {x.title}</li>{/each}</ul>
											{/if}
											{#if openPrs.length}
												<p class="m-0">Still open, and staying open for you to merge or close:
													{#each openPrs as url, i (url)}{i ? ', ' : ''}<!-- eslint-disable-next-line svelte/no-navigation-without-resolve -- the goal's PR on Forgejo -->
													<a class="text-[var(--ds-brand)] underline" href={localPr(url) ? prHref(url, resolve('/local/pr')) : url} target={localPr(url) ? undefined : '_blank'} rel="noreferrer">{localPr(url) ? 'Local PR' : 'PR'} {prLabel(url)}</a>{/each}</p>
											{/if}
										</div>
									{/if}
									<Editor bind:value={reason} label="Why it ends here" placeholder="Why the goal ends here. Markdown." height={90} />
									<button type="submit" class="{btn()} self-start" disabled={busy || !reason.trim()}>End goal here</button>
								</form>
							{/if}
						</div>
					{/if}
				</aside>

				<div class="min-w-0 px-6 py-8 @3xl:col-start-1 @3xl:row-start-2 @3xl:px-10 @3xl:pt-0">
					<div class="mx-auto flex max-w-[1200px] flex-col gap-9">
						<!-- Progress: the groups as a list and the picked one beside it; Decisions: the record, a kind at a time. -->
						<section class="flex flex-col gap-4">
							<PRTabs label="Goal sections" bind:value={tab} items={[{ id: 'progress', label: 'Progress', count: got.groups.length }, { id: 'decisions', label: 'Decisions', count: got.stages.length + got.corrections.length }]} />
							{#if tab === 'progress'}
								{#if got.groups.length}
									<div class="@container">
										<div class="grid gap-4 @2xl:grid-cols-[210px_minmax(0,1fr)] @4xl:grid-cols-[280px_minmax(0,1fr)]">
											<!-- Narrow, the list is a row of numbered chips above the group. -->
											<ol class="m-0 flex list-none flex-wrap gap-1 pl-0 @2xl:flex-col @2xl:flex-nowrap" aria-label="Groups">
												{#each got.groups as x (x.n)}
													{@const done = x.steps.filter((st) => st.doneMs).length}
													<li>
														<button
															type="button"
															data-testid="group-row"
															aria-current={x.n === pickedN}
															aria-label="Group {x.n}: {x.title}"
															class="flex w-full items-start gap-2 rounded-[var(--ds-radius)] border border-transparent px-2.5 py-2 text-left hover:bg-accent aria-[current=true]:border-border aria-[current=true]:bg-secondary"
															onclick={() => ((chosen = x.n), (more = false))}
														>
															<span class="mt-[7px] size-2 flex-none rounded-full bg-current {toneText(GROUP[x.state])}" aria-hidden="true"></span>
															<span class="font-mono text-[12px] leading-[22px] text-muted-foreground">{String(x.n).padStart(2, '0')}</span>
															<span class="hidden min-w-0 flex-1 flex-col gap-1 @2xl:flex">
																<span class="line-clamp-2 text-[13px] leading-[1.4]">{x.title}</span>
																<span class="flex items-center gap-2 text-[12px] text-muted-foreground">
																	{x.state.replaceAll('_', ' ')} · {done} of {x.steps.length}
																	<span class="h-1 min-w-6 flex-1 overflow-hidden rounded-full bg-muted"><span class="block h-full bg-[var(--ds-success)]" style:width="{x.steps.length ? (100 * done) / x.steps.length : 0}%"></span></span>
																</span>
															</span>
														</button>
													</li>
												{/each}
											</ol>
											{#if picked}
												{@const x = picked}
												<div class="flex min-w-0 flex-col gap-4 rounded-lg border border-border bg-card px-5 py-4" data-testid="group">
													<div class="flex flex-wrap items-center gap-x-3 gap-y-2">
														<h3 class="m-0 min-w-0 flex-1 basis-52 text-[16px] font-semibold leading-snug"><span class="font-mono text-[13px] font-normal text-muted-foreground">{String(x.n).padStart(2, '0')}</span> {x.title}</h3>
														<span class={pill(GROUP[x.state])}>{x.state.replaceAll('_', ' ')}</span>
														<!-- eslint-disable-next-line svelte/no-navigation-without-resolve -- the group's PR on Forgejo -->
														{#if x.prUrl && localPr(x.prUrl)}<a class="{tag} hover:bg-accent" href={prHref(x.prUrl, resolve('/local/pr'))}>Local PR {prLabel(x.prUrl)}</a>{:else if x.prUrl}<a class="{tag} hover:bg-accent" href={x.prUrl} target="_blank" rel="noreferrer">PR ↗</a>{/if}
														<span class="flex flex-none items-center gap-2" data-testid="group-action">
															{#if x.state === 'running' && x.sessionId}
																<button type="button" class={btn('primary')} onclick={() => openSession(x.sessionId)}>Open session</button>
															{/if}
															<!-- Any group not done yet: its work landed elsewhere, or it isn't needed. A closed group on an open PR
															     is done by that PR's merge, so it has nothing to click. -->
															{#if x.state !== 'done' && x.state !== 'carried' && !(x.state === 'closed' && x.prOpen)}
																<button type="button" class={btn('ghost')} disabled={busy} onclick={() => act(() => goal.groupDone({ goalId: id, n: x.n }))}>Group done</button>
															{/if}
														</span>
													</div>
												{#if x.stallSinceMs}
													<p class="m-0 text-[13px]" data-testid="goal-stall" role="status">{stallLabel(x.stallReview, x.stallSinceMs)}</p>
												{/if}
												{#if x.stats?.timeline.length}
													<div class="flex flex-col gap-1" data-testid="group-stages">
														<Stats compact stats={x.stats} tones={STAGE_TONES} words={STAGE_WORDS} />
														{#if counts(x.counts).length}<p class="m-0 {caption}" data-testid="stage-counts">{counts(x.counts).join(' · ')}</p>{/if}
														{#each deciders(x.n, ['draft', 'verify']) as line (line)}<p class="m-0 {caption}">{line}</p>{/each}
													</div>
												{/if}
												{#if x.largePr}<p class="m-0 text-[13px] text-[var(--ds-warning)]" data-testid="group-large-pr">{x.largePr}</p>{/if}
												{#if x.state === 'closed'}
													{#if x.look}<p class="m-0 text-[13px] text-[var(--ds-warning)]" data-testid="group-look">Before its PR merges, the goal's session looks at: {x.look}.</p>{/if}
													{#if x.prClosed}
														<p class="m-0 text-[13px] text-[var(--ds-warning)]" data-testid="group-pr-closed">Its PR was closed without a merge: nothing above it merges and no group starts until you reopen it. Group done gives it up: its commits land with the next PR.</p>
													{:else if x.prUrl && !x.prOpen}
														<p class="m-0 text-[13px] text-[var(--ds-warning)]">Its PR was closed without a merge: Group done ends the group.</p>
													{:else if x.prUrl && got.waitingPrs.includes(x.prUrl)}
														{@const below = got.waitingPrs[got.waitingPrs.indexOf(x.prUrl) - 1]}
														<p class="m-0 {caption}" data-testid="group-waits">{below ? `Its PR merges after ${prLabel(below)}.` : 'Its PR is the next to merge, once its CI passed (checked every minute).'}</p>
													{:else if x.prUrl && g.prs === GoalPrs.PER_GROUP}
														<p class="m-0 {caption}" data-testid="group-waits">Its PR goes through its final gate next, in the goal's session.</p>
													{:else if x.prUrl}
														<p class="m-0 {caption}">Its commits are on the goal's PR, waiting for your merge (checked every minute){ready ? '.' : '. The next group starts in the goal\'s session, on the same branch.'}</p>
													{:else}
														<p class="m-0 text-[13px] text-[var(--ds-warning)]">Nothing is merged: the next group starts on this group's branch.</p>
													{/if}
												{:else if x.state === 'not_started' && x.locked}
													<p class="m-0 {caption}">{x.locked}</p>
												{/if}
												{#if x.summary}
													<div class="flex flex-col items-start gap-1">
														<p class="m-0 text-[14px] leading-[1.55] whitespace-pre-line text-muted-foreground {more ? '' : 'line-clamp-3'}">{x.summary}</p>
														{#if x.summary.length > 240}<button type="button" class="text-[13px] text-muted-foreground underline hover:text-foreground" onclick={() => (more = !more)}>{more ? 'Less' : 'More'}</button>{/if}
													</div>
												{/if}
												<GroupSteps goalId={id} steps={x.steps} running={x.state === 'running'} verifying={x.verifying} ontick={() => act(async () => {})} />
												{#each approvedDraft(x.n) as approved (approved.n)}
													<details class="rounded-[var(--ds-radius)] border border-border" data-testid="approved-draft">
														<summary class="cursor-pointer px-3 py-1.5 text-[13px]">{approved.recorded ? 'Group plan' : 'Approved plan'}</summary>
														<Copyable text={approved.markdown}>
															<div {@attach fences} class="anvil-markdown border-t border-border px-3 py-2.5">
																<!-- eslint-disable-next-line svelte/no-at-html-tags -- rendered and sanitized on the server (anvil_core::markdown) -->
																{@html approved.html}
															</div>
														</Copyable>
													</details>
												{/each}
												{#if x.finishing || x.reviewActive}
													<div class="flex flex-wrap items-center gap-2" data-testid="finish-status">
														{#if x.finishing}
															<p class="m-0 text-[13px]" role="status">{finishingText(x.finishing, waitsFor)}</p>
														{:else if waitsFor}
															<p class="m-0 text-[13px]" role="status">Waiting: {waitsFor}</p>
														{:else}
															<p class="m-0 text-[13px]" role="status">review running in the background…</p>
														{/if}
														<button type="button" class={btn()} disabled={busy} onclick={() => act(() => goal.stopFinish({ goalId: id }))}>Stop</button>
													</div>
												{:else if x.finished && x.state === 'running'}
													<p class="m-0 text-[13px]" data-testid="finished">finish_group passed, but its close refused (the session says why): fix it, then Close.</p>
												{/if}
												{#if x.notes}<p class="m-0 text-[13px]">Notes: {x.notes}</p>{/if}
												{#if x.patchPath}<p class="m-0 {caption}">Unsaved work saved as {x.patchPath}</p>{/if}
												{#each got.deviations.filter((d) => d.groupN === x.n) as d (d.createdMs)}
													<p class="m-0 text-[13px]">Deviation: {d.text}</p>
												{/each}
												{#if got.history.some((h) => h.groupN === x.n)}
													<ul class="m-0 list-none pl-0 text-[13px]" data-testid="group-history" aria-label="Group {x.n}'s PR history">
														{#each got.history.filter((h) => h.groupN === x.n) as h, i (i)}
															<li><span class="text-muted-foreground">{new Date(Number(h.atMs)).toLocaleString()}</span> {h.text}</li>
														{/each}
													</ul>
												{/if}
												</div>
											{/if}
										</div>
									</div>
								{/if}
							{:else}
								<!-- Prose, so its lines stay short enough to read. -->
								<div class="flex max-w-[900px] flex-col gap-4">
									<div class="overflow-x-auto"><SegmentedControl label="Decision kinds" items={kindItems} value={shownKind} onchange={(k: string) => (kind = k)} /></div>
									{#if shownKind === 'corrections'}
										<section aria-label="Corrections" class="flex flex-col gap-3">
											{#if !adding}<button type="button" class="{btn('ghost')} self-start" onclick={() => (adding = true)}>+ Correction</button>{/if}
							{#each got.corrections as c (c.createdMs)}
												<Copyable text={c.text}>
													<div data-testid="correction" class="flex flex-col gap-1.5 rounded-lg border border-border bg-card px-4 py-3 text-[13px]">
														<span class="text-muted-foreground">{new Date(Number(c.createdMs)).toLocaleDateString()}</span>
														<div {@attach fences} class="anvil-markdown">
															<!-- eslint-disable-next-line svelte/no-at-html-tags -- rendered and sanitized on the server (anvil_core::markdown) -->
															{@html c.html}
														</div>
														{#if c.replaces}<span class="text-muted-foreground">(replaces “{c.replaces}”)</span>{/if}
														{#if c.accepted}
															<span class="text-muted-foreground">Accepted: review sessions check this wording.</span>
														{:else if c.issueId && c.replaces}
															<button type="button" class="{btn('ghost')} self-start" disabled={busy} onclick={() => act(() => goal.acceptCorrection({ goalId: id, issueId: c.issueId }))}>Accept</button>
														{/if}
													</div>
												</Copyable>
											{/each}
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
										</section>
									{:else if shownStage}
										{@const s = shownStage}
										{@const by = proposedBy(s.json)}
										{@const list = listOf(s.stage, s.json)}
										<div class="flex flex-col gap-3" data-testid="stage">
											<div class="flex flex-wrap items-center gap-2">
												<span class="text-[14px] font-medium">{KINDS[s.stage] ?? s.stage}</span>
												<span class={tag}>{decision(s.stage, s.json)}</span>
												{#if by}<span class={caption} data-testid="stage-by">by <button type="button" class="underline" onclick={() => openSession(by.id)}>{sessionName(by)}</button></span>{/if}
												<span class="flex-1"></span>
												{#if versions.length > 1}
													<!-- The other versions: plan 1 (denied) before plan 2, a checkpoint per group. -->
													<SegmentedControl
														label="Versions"
														items={versions.map((v, k) => ({ id: String(k), label: versionLabel(v.stage, v.n, v.json) }))}
														value={String(versions.indexOf(s))}
														onchange={(k: string) => (version = { ...version, [shownKind]: Number(k) })}
													/>
												{/if}
											</div>
											<Copyable text={s.markdown}>
												{#if list.facts.length}
													<ol class="m-0 flex list-none flex-col gap-2 pl-0" aria-label="Facts">
														{#each list.facts as f (f.id)}
															<li class="flex gap-3 rounded-lg border border-border bg-card px-4 py-3" data-testid="fact-card">
																<span class="w-5 flex-none text-right font-mono text-[12px] leading-[22px] text-muted-foreground">{f.id}</span>
																<div class="flex min-w-0 flex-1 flex-col gap-1.5">
																	<p class="m-0 text-[14px] leading-[1.55]">{f.text}</p>
																	{#if f.test}<p class="m-0 font-mono text-[12px] text-muted-foreground [overflow-wrap:anywhere]">{f.test}</p>{/if}
																</div>
															</li>
														{/each}
													</ol>
												{:else if list.challenges.length}
													<Challenges challenges={list.challenges} />
												{:else if list.groups.length}
													<ol class="m-0 flex list-none flex-col gap-2 pl-0" aria-label="Groups">
														{#each list.groups as x (x.n)}
															<li class="flex flex-wrap items-baseline gap-x-3 gap-y-1 rounded-lg border border-border bg-card px-4 py-3" data-testid="group-card">
																<span class="w-5 flex-none text-right font-mono text-[12px] text-muted-foreground">{x.n}</span>
																<span class="min-w-0 flex-1 basis-60 text-[14px] font-medium">{x.title}</span>
																<span class={caption}>{x.steps.length} {x.steps.length === 1 ? 'step' : 'steps'}{x.facts.length ? ` · ${x.facts.length === 1 ? 'fact' : 'facts'} ${x.facts.join(', ')}` : ''}</span>
															</li>
														{/each}
													</ol>
												{:else}
													<div {@attach fences} class="anvil-markdown rounded-lg border border-border bg-card px-5 py-4">
														<!-- eslint-disable-next-line svelte/no-at-html-tags -- rendered and sanitized on the server (anvil_core::markdown) -->
														{@html s.html}
													</div>
												{/if}
											</Copyable>
										</div>
									{/if}
								</div>
							{/if}
						</section>
					</div>
				</div>
			</div>
		{:else if id && !unread}
			<p class="px-10 pt-4 text-muted-foreground" role="status">Loading goal…</p>
		{/if}
	</div>
</div>
{:else if mode.known}
	<EmptyState
		title={mode.current === Mode.PAIR ? 'Goals are hidden in Pair mode.' : 'Goals are hidden in Quiet mode.'}
		text="They are kept, and show again in Assistant mode."
	/>
{/if}
