<!--
	One issue from a New issue session (goals/new-issue): the issue, Save or File on Forgejo while it can be, each
	proposal with your decision and feedback, and the conversation read from the session's transcript. Export as
	markdown downloads the whole record.
-->
<script lang="ts">
	import { page } from '$app/state';
	import { resolve } from '$app/paths';
	import { ConnectError } from '@connectrpc/connect';
	import { issue as issues } from '#lib/api.ts';
	import IssueActions from '#lib/IssueActions.svelte';
	import { secondary } from '#lib/ui.ts';
	import type { GetIssueResponse } from '../../../client/anvil/v1/issue_pb.ts';

	const id = $derived(page.url.searchParams.get('id') ?? '');
	let got = $state<GetIssueResponse>();
	let error = $state('');

	async function load() {
		try {
			got = await issues.getIssue({ id });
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

<div class="flex flex-col gap-4 pb-8">
	<a class="text-[length:var(--type-control)] text-muted-foreground hover:underline" href={resolve('/local')}>← Local</a>
	{#if error}<p role="alert" class="text-destructive">{error}</p>{/if}
	{#if got?.issue}
		{@const i = got.issue}
		<header class="flex items-baseline gap-3">
			<h1 class="mr-auto text-xl font-semibold">{i.title}</h1>
			<button type="button" class={secondary} onclick={exportMarkdown}>Export as markdown</button>
		</header>
		<p class="text-[length:var(--type-caption)] text-muted-foreground">{i.cwd} · {new Date(Number(i.createdMs)).toLocaleString()}</p>
		<IssueActions issue={i} onchange={() => void load()} />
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
