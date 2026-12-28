<!-- One commit on a phone: its message and details above its files, which read as Changes' do, with marks of its own. -->
<script lang="ts">
	import PhoneChanges from '#lib/changes/PhoneChanges.svelte';
	import { noun } from '#lib/comments.svelte.ts';
	import { Changes } from '#lib/changes/state.svelte.ts';
	import { ago, full, short } from '#lib/pr/timeline.ts';
	import TopBar from '#lib/shell/TopBar.svelte';
	import type { GetCommitResponse } from '../../client/anvil/v1/pr_pb.ts';
	import type { Commits } from './state.svelte.ts';

	let { commits, detail }: { commits: Commits; detail: GetCommitResponse } = $props();

	// The same for as long as this commit is open: PhoneCommits.svelte draws another one afresh.
	const changes = new Changes(() => commits.changes());
	const c = $derived(detail.commit);
	const { at, list, sha } = $derived(commits);
	const quiet = 'text-[13px] text-muted-foreground';
</script>

{#if !changes.open}<TopBar sub={at < 0 ? `Commit ${short(sha)}` : `Commit ${at + 1} of ${list?.length} · ${short(sha)}`} back={commits.href()} />{/if}
<PhoneChanges {changes}>
	{#snippet head()}
		{#if c}
			<section class="flex flex-col gap-2 border-b border-border px-4 pt-4 select-text" aria-label="Commit">
				<h2 class="text-[19px] leading-[1.3] font-[650] [overflow-wrap:anywhere]">{c.subject}</h2>
				{#if c.body}<p class="whitespace-pre-wrap [overflow-wrap:anywhere]">{c.body}</p>{/if}
				<p class="{quiet} [overflow-wrap:anywhere]">
					{c.author} · <time datetime={c.authoredAt} title={full(c.authoredAt)}>{ago(c.authoredAt)}</time> ·
					{#if detail.parent}Parent <code>{short(detail.parent)}</code> → <code>{short(c.sha)}</code>{:else}Initial commit{/if}
				</p>
				<details class={quiet}>
					<summary class="flex min-h-11 cursor-pointer items-center">Full details</summary>
					<p class="pb-3 [overflow-wrap:anywhere]">
						Commit <code>{c.sha}</code><br />
						Authored by {c.author}, {full(c.authoredAt)}<br />
						Committed by {c.committer}, {full(c.committedAt)}
					</p>
					<p class="pb-3">What you view here counts for this commit only, not for the {noun()}.</p>
				</details>
				{#if c.url}
					<!-- eslint-disable-next-line svelte/no-navigation-without-resolve -- the commit on Forgejo, not an app route -->
					<a class="{quiet} -mt-2 inline-flex min-h-11 items-center self-start" href={c.url} target="_blank" rel="noreferrer">On Forgejo ↗</a>
				{/if}
			</section>
		{/if}
	{/snippet}
</PhoneChanges>
