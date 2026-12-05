<!--
	One terminal session at full width (agent terminals): opened from the session list or expanded from a review's
	panel. Back to the review returns to that panel with the same session. An ended one shows its last screen, and an
	agent's conversation can be resumed from here.
-->
<script lang="ts">
	import { page } from '$app/state';
	import { resolve } from '$app/paths';
	import { issue, terminal } from '#lib/api.ts';
	import Terminal from '#lib/Terminal.svelte';
	import ProposalReview from '#lib/ProposalReview.svelte';
	import { proposals } from '#lib/issues.svelte.ts';
	import IssueActions from '#lib/IssueActions.svelte';
	import type { Issue } from '../../../client/anvil/v1/issue_pb.ts';
	import { folderName, kindLabel, sessions } from '#lib/terminals.svelte.ts';
	import { ghost, secondary } from '#lib/ui.ts';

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
</script>

<svelte:head><title>{s ? `${kindLabel(s.kind)} · ${folderName(s.cwd)}` : 'Terminal'} · Anvil</title></svelte:head>

<div class="flex min-h-0 flex-1 flex-col gap-2 pb-4">
	<header class="flex shrink-0 items-center gap-3">
		<h1 class="mr-auto text-xl font-semibold tracking-tight">{s ? `${kindLabel(s.kind)} · ${folderName(s.cwd)}` : 'Terminal'}</h1>
		{#if s?.folderGone}<span class="text-[length:var(--type-caption)] text-amber-600 dark:text-amber-400">folder gone</span>{/if}
		{#if s && !s.folderGone}
			<a class={ghost} href="{resolve('/local/review')}?path={encodeURIComponent(s.cwd)}&terminal={encodeURIComponent(s.id)}" aria-label="Back to the review panel">Collapse</a>
		{/if}
		{#if s?.running}<button type="button" class={secondary} onclick={() => void terminal.stopTerminal({ id })}>Stop</button>{/if}
		{#if s?.resumable}<button type="button" class={secondary} onclick={() => void terminal.resumeTerminal({ id })}>Resume</button>{/if}
	</header>
	{#if s}<p class="text-[length:var(--type-control)] text-muted-foreground">{s.cwd}</p>{/if}
	{#if !s || s.running}
		<div class="flex min-h-0 flex-1 gap-3">
			{#key id}<Terminal {id} />{/key}
			{#if proposal}
				<aside class="w-[28rem] shrink-0 min-h-0"><ProposalReview {proposal} {onapproved} /></aside>
			{:else if approved}
				<aside class="flex w-[28rem] shrink-0 flex-col gap-2 rounded-md border bg-card p-3" aria-label="Approved issue">
					<h2 class="text-lg font-semibold">{approved.title}</h2>
					<IssueActions issue={approved} onchange={(i: Issue) => (approved = i)} />
					<a class="text-[length:var(--type-control)] underline" href="{resolve('/local/issue')}?id={encodeURIComponent(approved.id)}">Open the issue</a>
				</aside>
			{/if}
		</div>
	{:else}
		<p class="text-[length:var(--type-control)] text-muted-foreground" role="status">Ended {new Date(s.endedAt).toLocaleString()}{s.exitCode ? ` (exit ${s.exitCode})` : ''}. Its last screen:</p>
		<pre class="min-h-0 flex-1 overflow-auto rounded-md bg-black p-2 font-mono text-[13px] text-white" data-testid="last-screen">{s.lastScreen}</pre>
	{/if}
</div>
