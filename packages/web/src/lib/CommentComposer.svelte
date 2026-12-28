<script lang="ts">
	import Editor from './Editor.svelte';
	// The donor's ChangesCommentComposer: text for a new comment, a reply, or a draft being edited. "Add to review" keeps
	// it as a draft (⌘↩); "Comment now" posts it alone. "+ line above" and "+ line below" make it cover more lines.
	// Escape closes it and keeps its text; Cancel drops it.
	import { canWiden, close, comments, discard, isLocal, linesOf, postNow, saveDraft, typeText, widen } from '#lib/comments.svelte.ts';
	import { btn } from '@anvil/design-system';

	const c = $derived(comments.composer);
	const ready = $derived(!!c?.body.trim() && !comments.busy);
</script>

{#if c}
	<form
		class="flex flex-col gap-2 rounded-md border bg-background p-2 font-sans text-foreground"
		data-testid="comment-composer"
		onsubmit={(e) => {
			e.preventDefault();
			if (ready) void saveDraft(c);
		}}
	>
		{#if !c.replyTo && c.line}
			<div class="flex items-center gap-1 text-[length:var(--type-caption)] text-muted-foreground">
				<span class="mr-1" data-testid="composer-lines">On {linesOf(c)}</span>
				<button type="button" class={btn('ghost')} disabled={!canWiden(c, 'above')} onclick={() => widen(c, 'above')}>+ line above</button>
				<button type="button" class={btn('ghost')} disabled={!canWiden(c, 'below')} onclick={() => widen(c, 'below')}>+ line below</button>
			</div>
		{/if}
		<Editor
			bind:value={() => c.body, typeText}
			label={c.replyTo ? 'Reply' : 'Comment'}
			placeholder={c.replyTo ? 'Reply…' : 'Leave a comment'}
			height={100}
			readonly={comments.sending}
			onsave={() => c && ready && void saveDraft(c)}
			oncancel={close}
		/>
		{#if c.gone}<p class="text-[length:var(--type-caption)] text-muted-foreground" role="status">This comment was sent or deleted meanwhile. Adding your text makes a new one.</p>{/if}
		{#if c.elsewhere}
			<div class="text-[length:var(--type-caption)] text-muted-foreground" role="status" data-testid="elsewhere">
				This comment was changed elsewhere. Saving replaces that text with yours. It says:
				<p class="mt-1 max-h-24 overflow-y-auto whitespace-pre-wrap text-foreground">{c.elsewhere}</p>
			</div>
		{/if}
		{#if comments.error}<p class="text-[length:var(--type-caption)] text-[var(--ds-danger)]" role="alert">{comments.error}</p>{/if}
		<div class="flex items-center gap-2">
			<button type="submit" class={btn('primary')} disabled={!ready}>{c.draft ? 'Save draft' : 'Add to review'}</button>
			{#if !c.draft && !isLocal()}
				<button type="button" class={btn()} disabled={!ready} onclick={() => postNow(c)}>{c.replyTo ? 'Reply now' : 'Comment now'}</button>
			{/if}
			<button type="button" class={btn('ghost')} onclick={discard}>Cancel</button>
		</div>
	</form>
{/if}
