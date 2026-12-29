<script lang="ts">
	// What sits under one line of a diff: its threads, the reader's drafts on it, and the composer when opened there.
	import CommentComposer from '#lib/CommentComposer.svelte';
	import DraftView from '#lib/DraftView.svelte';
	import PostedToInbox from '#lib/PostedToInbox.svelte';
	import ThreadView from '#lib/ThreadView.svelte';
	import { at, comments, draftsAt, threadsAt, type Spot } from '#lib/comments.svelte.ts';

	let { spot }: { spot: Spot } = $props();
	const composing = $derived(!!comments.composer && !comments.composer.replyTo && !comments.composer.draft && at(spot)(comments.composer));
</script>

<div class="flex flex-col gap-2 px-3 py-2 empty:hidden" data-testid="line-comments" data-spot={`${spot.side}:${spot.line}`}>
	{#each threadsAt(spot) as t (t.id)}<ThreadView thread={t} />{/each}
	{#each draftsAt(spot) as d (d.id)}<DraftView draft={d} />{/each}
	{#if comments.posted && at(spot)(comments.posted)}<PostedToInbox />{/if}
	{#if composing}<CommentComposer />{/if}
</div>
