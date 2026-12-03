<script lang="ts">
	// One draft (the donor's ChangesDraftComment): kept in Anvil until the review is submitted.
	import CommentComposer from '#lib/CommentComposer.svelte';
	import { comments, deleteDraft, open } from '#lib/comments.svelte.ts';
	import { ghost } from '#lib/ui.ts';
	import type { ReviewDraft } from '../client/anvil/v1/pr_pb.ts';

	let { draft }: { draft: ReviewDraft } = $props();
	const earlier = $derived(!!comments.data && draft.headSha !== comments.data.headSha);
</script>

{#if comments.composer?.draft === draft.id}
	<CommentComposer />
{:else}
	<div class="rounded-md border border-dashed bg-background p-2 font-sans text-foreground" data-testid="draft">
		<div class="flex items-center gap-2 text-[length:var(--type-caption)] text-muted-foreground">
			<span class="rounded-full border px-2 font-medium">Draft</span>
			{#if earlier}<span>Written on an earlier commit: the review adds it to its text.</span>{/if}
			<button
				type="button"
				class="{ghost} ml-auto"
				onclick={() => open({ path: draft.path, side: draft.side, line: draft.line, replyTo: draft.replyTo || undefined, draft: draft.id, body: draft.body })}
				>Edit</button
			>
			<button type="button" class={ghost} disabled={comments.busy} onclick={() => deleteDraft(draft.id)}>Delete</button>
		</div>
		<p class="mt-1 whitespace-pre-wrap text-[length:var(--type-control)]">{draft.body}</p>
	</div>
{/if}
