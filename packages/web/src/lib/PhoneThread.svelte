<!--
	One review thread on a phone, to read: who wrote what, oldest first, folded once resolved. `away` from its line, it says
	where it is and shows the code it was written on. `children`: its buttons.
-->
<script lang="ts">
	import type { Snippet } from 'svelte';
	import { phone } from '@anvil/design-system';
	import { threadHunk, threadPlace, threadStatus } from '#lib/comments.svelte.ts';
	import { ago, full } from '#lib/pr/timeline.ts';
	import type { ReviewThread } from '../client/anvil/v1/pr_pb.ts';
	import { fences } from './diagrams/fences.ts';

	let { thread, away = false, open = $bindable(), children }: { thread: ReviewThread; away?: boolean; open?: boolean; children?: Snippet } = $props();

	const status = $derived(threadStatus(thread));
	const hunk = $derived(away ? threadHunk(thread) : '');
	const about = $derived([thread.outdated && 'Not on this diff', status].filter(Boolean).join(' · '));
	const quiet = 'text-[13px] text-muted-foreground';
</script>

{#snippet words(who: string, what: string, at: string)}
	<p class="min-w-0 [overflow-wrap:anywhere]"><b class="font-[650]">{who}</b> {what} <time class="{quiet} whitespace-nowrap" datetime={at} title={full(at)}>{ago(at)}</time></p>
{/snippet}

{@render words(thread.comments[0]?.author ?? '', 'commented on code', thread.comments[0]?.createdAt ?? '')}
{#if away || about}
	<p class="{quiet} [overflow-wrap:anywhere]">{#if away}<code class="font-mono">{threadPlace(thread)}</code>{about && ' · '}{/if}{about}</p>
{/if}
{#if !status || open}
	{#if hunk}<pre class="overflow-x-auto rounded-[var(--ds-radius)] bg-muted px-3 py-2 font-code text-[12px]">{hunk}</pre>{/if}
	{#each thread.comments as c, i (c.id)}
		{#if i}{@render words(c.author, 'answered', c.createdAt)}{/if}
		<!-- eslint-disable-next-line svelte/no-at-html-tags -- sanitized on the server (crates/core/src/markdown.rs) -->
		{#if c.bodyHtml}<div {@attach fences} class="anvil-markdown [overflow-wrap:anywhere]">{@html c.bodyHtml}</div>{/if}
	{/each}
{/if}
{#if status || children}
	<div class="flex flex-wrap gap-2">
		{#if status}
			<button type="button" class={phone.btn('default', true)} aria-expanded={!!open} onclick={() => (open = !open)}>{open ? 'Fold' : `Show ${thread.comments.length} ${thread.comments.length === 1 ? 'comment' : 'comments'}`}</button>
		{/if}
		{@render children?.()}
	</div>
{/if}
