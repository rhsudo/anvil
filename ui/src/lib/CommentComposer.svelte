<script lang="ts">
	// The donor's ChangesCommentComposer: text for a new comment, a reply, or a draft being edited. "Add to review" keeps
	// it as a draft (⌘↩); "Comment now" posts it alone. Forgejo comments are on one line: there are no ranges.
	import { close, comments, isLocal, postNow, saveDraft } from '#lib/comments.svelte.ts';
	import { btn } from '@anvil/design-system';

	const c = $derived(comments.composer);
	const ready = $derived(!!c?.body.trim() && !comments.busy);
	const focus = (el: HTMLTextAreaElement) => el.focus();
	function onkeydown(e: KeyboardEvent) {
		// An input method (CJK, accents) uses Enter to finish a word: never save half of it. Safari sends that Enter after
		// the composition ends, with isComposing false and keyCode 229.
		if (e.isComposing || e.keyCode === 229) return;
		if (e.key === 'Enter' && (e.metaKey || e.ctrlKey) && c && ready) {
			e.preventDefault();
			void saveDraft(c);
		} else if (e.key === 'Escape') close();
	}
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
		<textarea
			class="min-h-20 w-full resize-y rounded-md border border-input bg-background px-2.5 py-1.5 text-[length:var(--type-control)] focus-visible:outline-2 focus-visible:outline-ring"
			aria-label={c.replyTo ? 'Reply' : 'Comment'}
			placeholder={c.replyTo ? 'Reply…' : 'Leave a comment'}
			bind:value={c.body}
			{onkeydown}
			{@attach focus}
		></textarea>
		{#if comments.error}<p class="text-[length:var(--type-caption)] text-[var(--ds-danger)]" role="alert">{comments.error}</p>{/if}
		<div class="flex items-center gap-2">
			<button type="submit" class={btn('primary')} disabled={!ready}>{c.draft ? 'Save draft' : 'Add to review'}</button>
			{#if !c.draft && !isLocal()}
				<button type="button" class={btn()} disabled={!ready} onclick={() => postNow(c)}>{c.replyTo ? 'Reply now' : 'Comment now'}</button>
			{/if}
			<button type="button" class={btn('ghost')} onclick={close}>Cancel</button>
		</div>
	</form>
{/if}
