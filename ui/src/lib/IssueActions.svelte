<!--
	What you can do with an approved issue (goals/new-issue): Save keeps it in Anvil's work record; File on Forgejo
	(only when the repository's origin is on the configured Forgejo) saves it and creates it there with Anvil's token.
	A refusal is shown and the issue stays saved, to file again. Its type (bug, idea, correction, work) can be set
	before or after saving (goals/workflow-in-app).
-->
<script lang="ts">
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
</script>

<div class="flex flex-col gap-2" role="group" aria-label="Issue actions">
	<SegmentedControl label="Type" items={types} value={issue.type} onchange={(t: string) => act('Typing', () => issues.setIssueType({ id: issue.id, type: t }))} />
	{#if issue.progress === 'filed'}
		<p class="text-[length:var(--type-control)]">
			Filed on Forgejo:
			<!-- eslint-disable-next-line svelte/no-navigation-without-resolve -- Forgejo's page, outside Anvil -->
			<a class="underline" href={issue.forgejoUrl} target="_blank" rel="noreferrer">{issue.forgejoUrl}</a>
		</p>
	{:else}
		<p class="text-[length:var(--type-caption)] text-muted-foreground" data-testid="issue-progress">
			{issue.progress === 'saved' ? 'Saved in Anvil, not filed.' : 'Approved. Save it, or file it on Forgejo.'}
		</p>
		<div class="flex flex-wrap gap-2">
			{#if issue.progress === 'approved'}
				<button type="button" class={btn()} disabled={!!busy} onclick={() => act('Saving', () => issues.saveIssue({ id: issue.id }))}>Save</button>
			{/if}
			{#if issue.forgejoRepo}
				<button type="button" class={btn('primary')} disabled={!!busy} onclick={() => act('Filing', () => issues.fileIssue({ id: issue.id }))}
					>File on Forgejo</button
				>
			{:else}
				<span class="self-center text-[length:var(--type-caption)] text-muted-foreground">Its origin is not on the configured Forgejo, so it can only be saved.</span>
			{/if}
			{#if busy}<span class="self-center text-[length:var(--type-caption)] text-muted-foreground" role="status">{busy}…</span>{/if}
		</div>
	{/if}
	{#if error}<p role="alert" class="text-[var(--ds-danger)]">{error}</p>{/if}
</div>
