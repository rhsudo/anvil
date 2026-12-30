<script lang="ts">
	// One draft (the donor's ChangesDraftComment): kept in Anvil until the review is submitted. An AI review's finding
	// (G14b) shows its severity, its lines when it spans several, and how pi confirmed it.
	import CommentComposer from '#lib/CommentComposer.svelte';
	import { comments, deleteDraft, edit, isLocal, postToInbox } from '#lib/comments.svelte.ts';
	import { btn, press } from '@anvil/design-system';
	import { assistant } from '#lib/mode.svelte.ts';
	import type { ReviewDraft } from '../client/anvil/v1/pr_pb.ts';

	let { draft }: { draft: ReviewDraft } = $props();
	// A local review's head moves with every edit: a draft shows under its line while the line is in the diff.
	const earlier = $derived(!!comments.data && !isLocal() && draft.headSha !== comments.data.headSha);
	const range = $derived(draft.startLine && draft.startLine < draft.line ? `Lines ${draft.startLine}–${draft.line}` : '');
	let posting = $state(false);
	let error = $state('');
	async function post() {
		error = '';
		posting = true;
		if (!(await postToInbox(draft))) error = comments.error;
		posting = false;
	}
	const tone: Record<string, string> = {
		important: 'border-[var(--ds-danger-border)] text-[var(--ds-danger)]',
		nit: 'border-[var(--ds-warning-border)] text-[var(--ds-warning)]',
		pre_existing: 'border-border text-muted-foreground'
	};
</script>

{#if comments.composer?.draft === draft.id}
	<CommentComposer />
{:else}
	<div class="rounded-md border border-dashed bg-background p-2 font-sans text-foreground" data-testid="draft">
		<div class="flex items-center gap-2 text-[length:var(--type-caption)] text-muted-foreground">
			<span class="rounded-full border px-2 font-medium">Draft</span>
			{#if draft.severity}<span class="rounded-full border px-2 font-medium {tone[draft.severity] ?? ''}" data-testid="severity">{draft.severity.replace('_', ' ')}</span>{/if}
			{#if draft.ai && assistant()}<span>AI review</span>{/if}
			{#if range}<span class="font-mono" data-testid="draft-range">{range}</span>{/if}
			{#if earlier}<span>Written on an earlier commit: the review adds it to its text.</span>{/if}
			<button
				type="button"
				class="{btn('ghost')} ml-auto"
				disabled={posting}
				onclick={() => edit(draft)}
				>Edit</button
			>
			<button type="button" class={btn('ghost')} disabled={comments.busy} onclick={press(() => deleteDraft(draft.id))}>Delete</button>
			{#if isLocal()}<button type="button" class={btn()} disabled={comments.busy} onclick={press(post)}>{posting ? 'Posting…' : 'Post to inbox'}</button>{/if}
		</div>
		<p class="mt-1 whitespace-pre-wrap text-[length:var(--type-control)]">{draft.body}</p>
		{#if error}<p role="alert" class="mt-1 text-[length:var(--type-caption)] text-[var(--ds-danger)]">{error}</p>{/if}
		{#if draft.reasoning}
			<details class="mt-1 text-[length:var(--type-caption)] text-muted-foreground">
				<summary class="cursor-pointer">Reasoning</summary>
				<p class="mt-1 whitespace-pre-wrap">{draft.reasoning}</p>
			</details>
		{/if}
	</div>
{/if}
