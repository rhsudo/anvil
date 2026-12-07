<!--
	One issue from a New issue session (goals/new-issue): the issue, Save or File on Forgejo while it can be, each
	proposal with your decision and feedback, and the conversation read from the session's transcript. Export as
	markdown downloads the whole record. A saved issue can be set up as a goal (goals/group-sessions), and links to its
	goals.
-->
<script lang="ts">
	import { page } from '$app/state';
	import { resolve } from '$app/paths';
	import { ConnectError } from '@connectrpc/connect';
	import { goto } from '$app/navigation';
	import { goal, issue as issues } from '#lib/api.ts';
	import type { Goal } from '../../../client/anvil/v1/goal_pb.ts';
	import IssueActions from '#lib/IssueActions.svelte';
	import { btn, Toolbar } from '@anvil/design-system';
	import type { GetIssueResponse } from '../../../client/anvil/v1/issue_pb.ts';

	const id = $derived(page.url.searchParams.get('id') ?? '');
	let got = $state<GetIssueResponse>();
	let error = $state('');

	let goals = $state<Goal[]>([]);
	let starting = $state(false);

	async function load() {
		try {
			got = await issues.getIssue({ id });
			goals = (await goal.listGoals({})).goals.filter((g) => g.issueId === id);
			error = '';
		} catch (e) {
			error = ConnectError.from(e).rawMessage;
		}
	}
	$effect(() => {
		if (id) void load();
	});

	const proposals = $derived((got?.stages ?? []).filter((s) => s.stage === 'proposal'));
	const conversation = $derived(got?.stages.find((s) => s.stage === 'interview'));
	const decided = (json: string) => {
		const j = JSON.parse(json || '{}') as { decision?: string; feedback?: string };
		return { decision: (j.decision ?? 'not decided').replaceAll('_', ' '), feedback: j.feedback ?? '' };
	};

	// A goal being set up or worked on hides Set up goal (Anvil refuses a second one).
	const live = $derived(goals.some((g) => g.progress === 'setup' || g.progress === 'ready'));

	async function setUp(kind: string) {
		starting = true;
		error = '';
		try {
			const r = await goal.startSetup({ issueId: id, kind });
			// eslint-disable-next-line svelte/no-navigation-without-resolve -- the route is resolved; only the query differs
			await goto(`${resolve('/local/terminal')}?id=${encodeURIComponent(r.sessionId)}`);
		} catch (e) {
			error = ConnectError.from(e).rawMessage;
		} finally {
			starting = false;
		}
	}

	function exportMarkdown() {
		if (!got?.issue) return;
		const a = document.createElement('a');
		a.href = URL.createObjectURL(new Blob([got.markdown], { type: 'text/markdown' }));
		a.download = `${got.issue.title.replace(/[^\w -]+/g, '').trim() || 'issue'}.md`;
		a.click();
		URL.revokeObjectURL(a.href);
	}
</script>

<svelte:head><title>{got?.issue?.title ?? 'Issue'} · Anvil</title></svelte:head>

<div class="grid h-full min-h-0 grid-cols-[minmax(0,1fr)] grid-rows-[auto_minmax(0,1fr)]">
	<Toolbar title={got?.issue?.title ?? 'Issue'}>
		{#snippet lead()}<a class="font-mono text-[11px] uppercase tracking-[.06em] text-muted-foreground hover:text-foreground" href={resolve('/local')}>← Local</a>{/snippet}
		{#if got?.issue}<button type="button" class={btn()} onclick={exportMarkdown}>Export as markdown</button>{/if}
	</Toolbar>
	<div class="min-h-0 overflow-y-auto">
		<div class="mx-auto flex max-w-5xl flex-col gap-4 px-6 pt-4 pb-8">
			{#if error}<p role="alert" class="text-[var(--ds-danger)]">{error}</p>{/if}
			{#if got?.issue}
				{@const i = got.issue}
				<p class="text-[length:var(--type-caption)] text-muted-foreground">{i.cwd} · {new Date(Number(i.createdMs)).toLocaleString()}</p>
				<IssueActions issue={i} onchange={() => void load()} />
				{#if (i.progress === 'saved' || i.progress === 'filed') && !live}
					<div class="flex flex-wrap gap-2">
						<button type="button" class={btn('primary')} disabled={starting} onclick={() => setUp('claude')}>Set up goal with Claude Code</button>
						<button type="button" class={btn()} disabled={starting} onclick={() => setUp('pi')}>Set up goal with pi</button>
					</div>
				{/if}
				{#if goals.length}
					<ul class="flex flex-col gap-1 text-[length:var(--type-control)]" aria-label="Goals of this issue">
						{#each goals as g (g.id)}
							<li><a class="underline" href="{resolve('/local/goal')}?id={encodeURIComponent(g.id)}">Goal: {g.title}</a> <span class="text-muted-foreground">· {g.progress.replaceAll('_', ' ')}</span></li>
						{/each}
					</ul>
				{/if}
				<pre class="whitespace-pre-wrap rounded-md border bg-card p-3 font-sans text-[length:var(--type-prose)]" data-testid="issue-body">{i.body}</pre>

				{#if proposals.length}
					<section aria-label="Proposals" class="flex flex-col gap-2">
						<h2 class="font-semibold">Proposals</h2>
						{#each proposals as p (p.n)}
							{@const d = decided(p.json)}
							<details class="rounded-md border p-2">
								<summary class="cursor-pointer">Proposal {p.n}: {d.decision}</summary>
								<pre class="mt-2 whitespace-pre-wrap font-sans">{p.markdown}</pre>
								{#if d.feedback}<pre class="mt-2 whitespace-pre-wrap rounded bg-muted p-2 font-sans" data-testid="feedback">{d.feedback}</pre>{/if}
							</details>
						{/each}
					</section>
				{/if}

				<section aria-label="Conversation" class="flex flex-col gap-2">
					<h2 class="font-semibold">Conversation</h2>
					{#if conversation}
						<pre class="whitespace-pre-wrap font-sans" data-testid="conversation">{conversation.markdown}</pre>
					{:else}
						<p class="text-muted-foreground">Read from the session's transcript when the issue is saved.</p>
					{/if}
				</section>
			{/if}
		</div>
	</div>
</div>
