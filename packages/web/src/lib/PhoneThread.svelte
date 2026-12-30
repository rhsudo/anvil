<!--
	One review thread on a phone: who wrote what, oldest first, then the reader's answers not sent yet; folded once resolved.
	`away` from its line, it says where it is and shows the code it was written on. `children`: more buttons.
-->
<script lang="ts">
	import type { Snippet } from 'svelte';
	import { phone, press } from '@anvil/design-system';
	import { comments, open as compose, repliesTo, setResolved, threadHunk, threadPlace, threadStatus } from '#lib/comments.svelte.ts';
	import { ago, full } from '#lib/pr/timeline.ts';
	import type { ReviewThread } from '../client/anvil/v1/pr_pb.ts';
	import { fences } from './diagrams/fences.ts';
	import PhoneDraft from './PhoneDraft.svelte';

	let { thread, away = false, open = $bindable(), children }: { thread: ReviewThread; away?: boolean; open?: boolean; children?: Snippet } = $props();

	const status = $derived(threadStatus(thread));
	const hunk = $derived(away ? threadHunk(thread) : '');
	const about = $derived([thread.outdated && 'Not on this diff', status].filter(Boolean).join(' · '));
	const shown = $derived(!status || !!open);
	let error = $state('');
	async function resolve() {
		error = '';
		if (!(await setResolved(thread.id, !thread.localResolved))) error = comments.error;
	}
	const quiet = 'text-[13px] text-muted-foreground';
</script>

{#snippet words(who: string, what: string, at: string)}
	<p class="min-w-0 [overflow-wrap:anywhere]"><b class="font-[650]">{who}</b> {what} <time class="{quiet} whitespace-nowrap" datetime={at} title={full(at)}>{ago(at)}</time></p>
{/snippet}

{@render words(thread.comments[0]?.author ?? '', 'commented on code', thread.comments[0]?.createdAt ?? '')}
{#if away || about}
	<p class="{quiet} [overflow-wrap:anywhere]">{#if away}<code class="font-mono">{threadPlace(thread)}</code>{about && ' · '}{/if}{about}</p>
{/if}
{#if shown}
	{#if hunk}<pre class="overflow-x-auto rounded-[var(--ds-radius)] bg-muted px-3 py-2 font-code text-[12px]">{hunk}</pre>{/if}
	{#each thread.comments as c, i (c.id)}
		{#if i}{@render words(c.author, 'answered', c.createdAt)}{/if}
		<!-- eslint-disable-next-line svelte/no-at-html-tags -- sanitized on the server (crates/core/src/markdown.rs) -->
		{#if c.bodyHtml}<div {@attach fences} class="anvil-markdown [overflow-wrap:anywhere]">{@html c.bodyHtml}</div>{/if}
	{/each}
	{#each repliesTo(thread.id) as d (d.id)}<PhoneDraft draft={d} />{/each}
{/if}
{#if error}<p role="alert" class="text-[14px] text-[var(--ds-danger)] [overflow-wrap:anywhere]">{error}</p>{/if}
<div class="flex flex-wrap gap-2">
	{#if shown}
		<button type="button" class={phone.btn('default', true)} onclick={() => compose({ path: thread.path, side: thread.side, line: thread.line, replyTo: thread.id, body: '' })}>Reply</button>
		<button type="button" class={phone.btn('default', true)} disabled={comments.busy} onclick={press(resolve)}>{thread.localResolved ? 'Unresolve (local)' : 'Resolve (local)'}</button>
	{/if}
	{#if status}
		<button type="button" class={phone.btn('default', true)} aria-expanded={shown} onclick={() => (open = !open)}>{open ? 'Fold' : `Show ${thread.comments.length} ${thread.comments.length === 1 ? 'comment' : 'comments'}`}</button>
	{/if}
	{@render children?.()}
</div>
