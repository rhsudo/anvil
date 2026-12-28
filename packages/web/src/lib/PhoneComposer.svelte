<!--
	The comment sheet on a phone, the desktop's CommentComposer: a new comment with the line it is on, a reply, or a comment
	not sent yet being edited. One for the page: Changes and Summary open it through comments.svelte.ts.
-->
<script lang="ts">
	import { PhoneSheet, PhoneTextField, phone } from '@anvil/design-system';
	import { close, comments, commentable, isLocal, postNow, saveDraft } from '#lib/comments.svelte.ts';

	const c = $derived(comments.composer);
	const ready = $derived(!!c?.body.trim() && !comments.busy);
	const title = $derived(!c ? 'Comment' : c.draft ? 'Edit comment' : c.replyTo ? 'Reply' : `Comment on line ${c.line}${c.side === 'before' ? ' (old)' : ''}`);
	/** Why a new comment can't go on this line. */
	const refused = $derived(
		!c || c.draft || c.replyTo || commentable(c)
			? ''
			: comments.data
				? 'This line takes no comment: it is not among the lines this pull request changes, or those next to them.'
				: 'The comments have not loaded yet.'
	);
</script>

<PhoneSheet {title} flush bind:open={() => !!c, (on: boolean) => void (on || close())}>
	{#if c}
		{#if c.quote}<pre class="mx-4 mb-3 max-h-32 overflow-auto rounded-[var(--ds-radius)] bg-muted px-3 py-2 font-code text-[12px] whitespace-pre-wrap [overflow-wrap:anywhere]" data-testid="quoted">{c.quote}</pre>{/if}
		{#if refused}
			<p class="px-4 text-muted-foreground" role="status">{refused}</p>
		{:else}
			<PhoneTextField label={c.replyTo ? 'Reply' : 'Comment'} multiline placeholder={c.replyTo ? 'Reply…' : 'Leave a comment'} bind:value={c.body} />
			<div class="px-4 pt-3">
				{#if comments.error}<p role="alert" class="pb-2 text-[14px] text-[var(--ds-danger)] [overflow-wrap:anywhere]">{comments.error}</p>{/if}
				<div class={phone.btns}>
					{#if !c.draft && !isLocal()}<button type="button" class={phone.btn()} disabled={!ready} onclick={() => postNow(c)}>{c.replyTo ? 'Reply now' : 'Comment now'}</button>{/if}
					<button type="button" class={phone.btn('primary')} disabled={!ready} onclick={() => saveDraft(c)}>{c.draft ? 'Save' : 'Add to review'}</button>
				</div>
				{#if !c.draft}<p class="pt-2 text-[13px] text-muted-foreground">Added to the review, only you see it until you finish it.</p>{/if}
			</div>
		{/if}
	{/if}
</PhoneSheet>
