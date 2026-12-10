<!--
	What you can do with an approved issue (goals/new-issue): Save keeps it in Anvil's work record; File on Forgejo
	(only when the repository's origin is on the configured Forgejo) saves it and creates it there with Anvil's token.
	A refusal is shown and the issue stays saved, to file again. Its type (bug, idea, correction, work) can be set
	before or after saving (goals/workflow-in-app). In a repository linked to an itsaplan project, filing goes there
	instead (File on itsaplan), and the filed issue's key opens it in Anvil's itsaplan pages.
-->
<script lang="ts">
	import { resolve } from '$app/paths';
	import { ConnectError } from '@connectrpc/connect';
	import { issue as issues } from './api.ts';
	import { btn, SegmentedControl } from '@anvil/design-system';
	import type { Issue } from '../client/anvil/v1/issue_pb.ts';

	let { issue, onchange = () => {} }: { issue: Issue; onchange?: (issue: Issue) => void } = $props();

	const types = ['bug', 'idea', 'correction', 'work'].map((t) => ({ id: t, label: t[0].toUpperCase() + t.slice(1) }));

	let busy = $state('');
	let error = $state('');

	async function act(what: 'Saving' | 'Filing' | 'Typing', call: () => Promise<{ issue?: Issue }>) {
		busy = what;
		error = '';
		try {
			const r = await call();
			if (r.issue) onchange(r.issue);
		} catch (e) {
			error = ConnectError.from(e).rawMessage;
			// A failed filing still saved it: show what is stored now.
			const now = await issues.getIssue({ id: issue.id }).catch(() => undefined);
			if (now?.issue) onchange(now.issue);
		} finally {
			busy = '';
		}
	}
	const row = 'grid grid-cols-[88px_minmax(0,1fr)] items-center gap-x-4';
	const label = 'font-mono text-[11px] uppercase tracking-[.06em] text-muted-foreground';
</script>

<!-- Labelled rows (Type, Forgejo), aligned with the issue page's State and Goal rows. -->
<div class="flex flex-col gap-2.5" role="group" aria-label="Issue actions">
	<div class={row}>
		<span class={label}>Type</span>
		<div class="w-fit"><SegmentedControl label="Type" items={types} value={issue.type} onchange={(t: string) => act('Typing', () => issues.setIssueType({ id: issue.id, type: t }))} /></div>
	</div>
	<div class={row}>
		<span class={label}>{issue.itsaplanKey || issue.itsaplanProject ? 'itsaplan' : 'Forgejo'}</span>
		{#if issue.itsaplanKey}
			<p class="m-0 min-w-0 truncate text-[length:var(--type-control)]" data-testid="itsaplan-key">
				<a class="underline" href="{resolve('/itsaplan/issue')}?id={issue.itsaplanId}">{issue.itsaplanKey}</a>
			</p>
		{:else if issue.progress === 'filed'}
			<p class="m-0 min-w-0 truncate text-[length:var(--type-control)]">
				<!-- eslint-disable-next-line svelte/no-navigation-without-resolve -- Forgejo's page, outside Anvil -->
				Filed: <a class="underline" href={issue.forgejoUrl} target="_blank" rel="noreferrer">{issue.forgejoUrl}</a>
			</p>
		{:else}
			<div class="flex flex-wrap items-center gap-2">
				<span class="text-[length:var(--type-control)] text-muted-foreground" data-testid="issue-progress"
					>{issue.progress === 'saved' ? 'Saved in Anvil, not filed.' : `Approved. Save it, or file it on ${issue.itsaplanProject ? 'itsaplan' : 'Forgejo'}.`}</span
				>
				{#if issue.progress === 'approved'}
					<button type="button" class={btn('primary')} disabled={!!busy} onclick={() => act('Saving', () => issues.saveIssue({ id: issue.id }))}>Save</button>
				{/if}
				{#if issue.itsaplanProject}
					<button type="button" class={btn()} disabled={!!busy} onclick={() => act('Filing', () => issues.fileIssue({ id: issue.id }))}>File on itsaplan</button>
				{:else if issue.forgejoRepo}
					<button type="button" class={btn()} disabled={!!busy} onclick={() => act('Filing', () => issues.fileIssue({ id: issue.id }))}>File on Forgejo</button>
				{:else}
					<span class="text-[length:var(--type-caption)] text-muted-foreground">Its origin is not on the configured Forgejo, so it can only be saved.</span>
				{/if}
				{#if busy}<span class="text-[length:var(--type-caption)] text-muted-foreground" role="status">{busy}…</span>{/if}
			</div>
		{/if}
	</div>
	{#if error}<p role="alert" class="m-0 pl-[104px] text-[var(--ds-danger)]">{error}</p>{/if}
</div>
