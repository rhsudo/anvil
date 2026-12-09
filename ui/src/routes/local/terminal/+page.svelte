<!--
	One terminal session at full width (agent terminals): opened from the session list or expanded from a review's
	panel. Back to the review returns to that panel with the same session. An ended one shows its last screen, and an
	agent's conversation can be resumed from here. A New issue session has Pause/Resume, Cancel and Close (once its
	issue is approved; Close saves it) instead of Stop, and restarts by itself when its CLI exits. A goal setup session
	shows its interview, facts or plan beside the terminal; Close (once the plan is approved) stores the goal. A group
	session shows its group's steps beside the terminal, live, and what its finish_group runs (the touched tests, the
	review) with Stop; Close (once finish_group passed) checks the commits.
-->
<script lang="ts">
	import { page } from '$app/state';
	import { resolve } from '$app/paths';
	import { goal, issue, terminal } from '#lib/api.ts';
	import Terminal from '#lib/Terminal.svelte';
	import ProposalReview from '#lib/ProposalReview.svelte';
	import InterviewPanel from '#lib/InterviewPanel.svelte';
	import FactsPanel from '#lib/FactsPanel.svelte';
	import GroupSteps from '#lib/GroupSteps.svelte';
	import { proposals } from '#lib/issues.svelte.ts';
	import IssueActions from '#lib/IssueActions.svelte';
	import type { Issue } from '../../../client/anvil/v1/issue_pb.ts';
	import { sessionName, sessionPlace, sessions } from '#lib/terminals.svelte.ts';
	import { btn, Toolbar } from '@anvil/design-system';
	import { ConnectError } from '@connectrpc/connect';

	const id = $derived(page.url.searchParams.get('id') ?? '');
	const s = $derived(sessions.list.find((x) => x.id === id));
	const proposal = $derived(proposals.list.find((p) => p.sessionId === id));

	// After an approval the proposal leaves the list; its issue stays beside the terminal for Save or File.
	let approved = $state<Issue | undefined>();
	async function onapproved(issueId: string) {
		approved = (await issue.getIssue({ id: issueId })).issue;
	}
	$effect(() => {
		if (proposal || approved?.sessionId !== id) approved = undefined;
	});

	// A setup or group session's goal, for the link to its page. A group session carries its own.
	let setupGoal = $state('');
	const goalId = $derived(s?.goalId || setupGoal);
	$effect(() => {
		setupGoal = '';
		if (s?.purpose !== 'setup') return;
		const session = s.id;
		void goal.listGoals({}).then((r) => (setupGoal = r.goals.find((g) => g.sessionId === session)?.id ?? ''));
	});

	let error = $state('');
	async function act(call: () => Promise<unknown>) {
		error = '';
		try {
			await call();
		} catch (e) {
			error = ConnectError.from(e).rawMessage;
		}
	}
	const live = $derived(s?.state === 'running' || s?.state === 'paused' || s?.state === 'crashing');
	const finishing: Record<string, string> = { tests: 'Running the touched tests', base: 'Running the red tests on the base', review: 'Reviewing the commits' };
</script>

<svelte:head><title>{s ? sessionName(s) : 'Terminal'} · Anvil</title></svelte:head>

<div class="grid h-full min-h-0 grid-cols-[minmax(0,1fr)] grid-rows-[auto_minmax(0,1fr)]">
	<Toolbar title={s ? sessionName(s) : 'Terminal'}>
		{#if s?.title}<span class="text-[length:var(--type-caption)] text-muted-foreground">{sessionPlace(s)}</span>{/if}
		{#if s?.folderGone}<span class="text-[length:var(--type-caption)] text-[var(--ds-warning)]">folder gone</span>{/if}
		{#if s && !s.folderGone}
			<a class={btn('ghost')} href="{resolve('/local/review')}?path={encodeURIComponent(s.cwd)}&terminal={encodeURIComponent(s.id)}" aria-label="Back to the review panel">Collapse</a>
		{/if}
		{#if s?.state}
			{#if s.state === 'crashing'}<span class="text-[length:var(--type-control)] text-[var(--ds-warning)]" role="status">keeps exiting</span>{/if}
			{#if s.state === 'running'}<button type="button" class={btn()} onclick={() => act(() => terminal.pauseSession({ id }))}>Pause</button>{/if}
			{#if s.state === 'paused'}<button type="button" class={btn()} onclick={() => act(() => terminal.resumeSession({ id }))}>Resume</button>{/if}
			{#if s.purpose === 'repo'}<label class="flex items-center gap-1 text-[length:var(--type-control)]" title="Anvil types one line into the session when its group's CI, AI review or PR changes"><input type="checkbox" checked={s.notify} onchange={(e) => act(() => terminal.setSessionNotify({ id, on: e.currentTarget.checked }))} /> PR updates</label>{/if}
			{#if live}<button type="button" class={btn()} onclick={() => act(() => terminal.cancelSession({ id }))}>Cancel</button>{/if}
			{#if s.canClose}<button type="button" class={btn('primary')} onclick={() => act(() => terminal.closeSession({ id }))}>Close</button>{/if}
		{:else}
			{#if s?.running}<button type="button" class={btn()} onclick={() => act(() => terminal.stopTerminal({ id }))}>Stop</button>{/if}
			{#if s?.resumable}<button type="button" class={btn()} onclick={() => act(() => terminal.resumeTerminal({ id }))}>Resume</button>{/if}
		{/if}
	</Toolbar>
	<div class="flex min-h-0 min-w-0 flex-col gap-2 px-4 pt-3 pb-4">
		{#if error}<p role="alert" class="text-[var(--ds-danger)]">{error}</p>{/if}
		{#if s}
			<p class="text-[length:var(--type-control)] text-muted-foreground">
				{s.cwd}
				{#if goalId}· <a class="underline" href="{resolve('/local/goal')}?id={encodeURIComponent(goalId)}">Open the goal</a>{/if}
			</p>
		{/if}
		{#if !s || s.running}
			<div class="flex min-h-0 flex-1 gap-3">
				{#key id}<Terminal {id} />{/key}
				{#if proposal}
					<aside class="w-[28rem] shrink-0 min-h-0">
						{#if proposal.kind === 'interview'}<InterviewPanel {proposal} />
						{:else if proposal.kind === 'facts'}<FactsPanel {proposal} />
						{:else}<ProposalReview {proposal} {onapproved} />{/if}
					</aside>
				{:else if (s?.purpose === 'group' || s?.purpose === 'repo') && s.steps.length}
					<aside class="flex w-[28rem] shrink-0 flex-col gap-2 overflow-auto rounded-md border bg-card p-3" aria-label="Steps">
						<h2 class="text-lg font-semibold">Steps</h2>
						<GroupSteps goalId={s.goalId} steps={s.steps} running={live} />
						{#if s.finishing}
							<div class="flex items-center gap-2" data-testid="finishing">
								<span class="text-[length:var(--type-control)]" role="status">finish_group: {finishing[s.finishing] ?? s.finishing}…</span>
								<button type="button" class={btn()} onclick={() => act(() => goal.stopFinish({ goalId: s.goalId }))}>Stop</button>
							</div>
						{/if}
					</aside>
				{:else if approved}
					<aside class="flex w-[28rem] shrink-0 flex-col gap-2 rounded-md border bg-card p-3" aria-label="Approved issue">
						<h2 class="text-lg font-semibold">{approved.title}</h2>
						<IssueActions issue={approved} onchange={(i: Issue) => (approved = i)} />
						<a class="text-[length:var(--type-control)] underline" href="{resolve('/local/issue')}?id={encodeURIComponent(approved.id)}">Open the issue</a>
					</aside>
				{/if}
			</div>
		{:else}
			<p class="text-[length:var(--type-control)] text-muted-foreground" role="status">{s.state === 'closed' ? 'Closed' : s.state === 'cancelled' ? 'Cancelled' : s.state === 'paused' ? 'Paused' : 'Ended'} {new Date(s.endedAt).toLocaleString()}{s.exitCode ? ` (exit ${s.exitCode})` : ''}. Its last screen:</p>
			<pre class="min-h-0 flex-1 overflow-auto rounded-md bg-black p-2 font-code text-[13px] text-white" data-testid="last-screen">{s.lastScreen}</pre>
		{/if}
	</div>
</div>
