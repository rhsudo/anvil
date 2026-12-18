<script lang="ts">
	import { fences } from './diagrams/fences.ts';
	// One review thread (the donor's review-thread and FeedbackCodeThread components): its comments oldest first, then the
	// reader's draft replies and Reply. Forgejo's API cannot resolve a conversation, so Resolve here is the reader's own
	// mark, kept in Anvil and labelled local; one resolved in Forgejo shows who resolved it. Resolved threads fold.
	import CommentComposer from '#lib/CommentComposer.svelte';
	import DraftView from '#lib/DraftView.svelte';
	import { comments, open, repliesTo, setResolved } from '#lib/comments.svelte.ts';
	import { btn } from '@anvil/design-system';
	import type { ReviewThread } from '../client/anvil/v1/pr_pb.ts';

	let { thread, onopen }: { thread: ReviewThread; /** Away from the diff: where it is, with a link to it. */ onopen?: () => void } = $props();
	const resolved = $derived(!!thread.forgejoResolvedBy || thread.localResolved);
	let expanded = $state(false);
	const replying = $derived(comments.composer?.replyTo === thread.id && !comments.composer.draft);
	const place = $derived(`${thread.path}:${thread.line}${thread.side === 'before' ? ' (old)' : ''}`);
	const hunk = $derived(thread.diffHunk.split('\n').filter((l) => !l.startsWith('@@')).slice(-4));
	const when = (at: string) => (at ? new Date(at).toLocaleString() : '');
	const status = $derived(
		[thread.forgejoResolvedBy && `Resolved in Forgejo by ${thread.forgejoResolvedBy}`, thread.localResolved && 'Resolved (local)']
			.filter(Boolean)
			.join(' · ')
	);
</script>

<div class="rounded-md border bg-background font-sans text-foreground" data-testid="thread" data-thread={thread.id}>
	{#if onopen}
		<div class="flex items-center gap-2 border-b px-3 py-1.5 text-[length:var(--type-caption)] text-muted-foreground">
			<code class="font-mono">{place}</code>
			{#if thread.outdated}<span class="rounded-full border px-2">Not on this diff</span>{/if}
			<button type="button" class="{btn('ghost')} ml-auto" onclick={onopen}>Open in Changes</button>
		</div>
		{#if hunk.length && !(resolved && !expanded)}
			<pre class="overflow-x-auto border-b bg-muted px-3 py-1 font-code text-[length:var(--type-code)]">{hunk.join('\n')}</pre>
		{/if}
	{/if}
	{#if resolved && !expanded}
		<div class="flex items-center gap-2 px-3 py-1.5 text-[length:var(--type-caption)] text-muted-foreground">
			<span data-testid="thread-status">{status}</span>
			<span>· {thread.comments.length} {thread.comments.length === 1 ? 'comment' : 'comments'}</span>
			<button type="button" class="{btn('ghost')} ml-auto" onclick={() => (expanded = true)}>Show</button>
		</div>
	{:else}
		<ol class="flex flex-col divide-y">
			{#each thread.comments as c (c.id)}
				<li class="px-3 py-2">
					<p class="text-[length:var(--type-caption)] text-muted-foreground">
						<b class="font-semibold text-foreground">{c.author}</b> · <time datetime={c.createdAt}>{when(c.createdAt)}</time>
					</p>
					<!-- eslint-disable-next-line svelte/no-at-html-tags -- sanitized on the server (crates/core/src/markdown.rs) -->
					<div {@attach fences} class="anvil-markdown mt-1 text-[length:var(--type-control)]">{@html c.bodyHtml}</div>
				</li>
			{/each}
		</ol>
		<div class="flex flex-col gap-2 px-3 pb-2 empty:hidden">
			{#each repliesTo(thread.id) as d (d.id)}<DraftView draft={d} />{/each}
			{#if replying}<CommentComposer />{/if}
		</div>
		<div class="flex items-center gap-2 border-t px-3 py-1.5 text-[length:var(--type-caption)] text-muted-foreground">
			{#if !replying}
				<button type="button" class={btn('ghost')} onclick={() => open({ path: thread.path, side: thread.side, line: thread.line, replyTo: thread.id, body: '' })}
					>Reply</button
				>
			{/if}
			{#if status}<span data-testid="thread-status">{status}</span>{/if}
			<button
				type="button"
				class="{btn('ghost')} ml-auto"
				disabled={comments.busy}
				title="Only you see this: Forgejo's API cannot resolve conversations."
				onclick={() => setResolved(thread.id, !thread.localResolved)}>{thread.localResolved ? 'Unresolve (local)' : 'Resolve (local)'}</button
			>
			{#if resolved}<button type="button" class={btn('ghost')} onclick={() => (expanded = false)}>Fold</button>{/if}
		</div>
	{/if}
</div>
