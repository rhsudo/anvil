<!--
	The comment sheet on a phone, the desktop's CommentComposer: a new comment with the line it is on, a reply, or a comment
	not sent yet being edited. One for the page: Changes and Summary open it through comments.svelte.ts. Closing it keeps its text.
-->
<script lang="ts">
	import { PhoneSheet, PhoneTextField, phone, press } from '@anvil/design-system';
	import { canWiden, close, comments, commentable, discard, isLocal, linesOf, noun, postNow, saveDraft, typeText, widen } from '#lib/comments.svelte.ts';

	const c = $derived(comments.composer);
	const ready = $derived(!!c?.body.trim() && !comments.busy);
	const title = $derived(!c ? 'Comment' : c.draft ? 'Edit comment' : c.replyTo ? 'Reply' : `Comment on ${linesOf(c)}`);
	/** Why a new comment can't go on this line. One begun while it could, can: it goes in the review's text. */
	const refused = $derived(
		!c || c.draft || c.replyTo || commentable(c) || (comments.data ? c.headSha !== comments.data.headSha : c.body)
			? ''
			: comments.data
				? `This line takes no comment: it is not among the lines this ${noun()} changes, or those next to them.`
				: 'The comments have not loaded yet.'
	);
</script>

<PhoneSheet {title} flush bind:open={() => !!c, (on: boolean) => void (on || close())}>
	{#if c}
		{#if c.quote}<pre class="mx-4 mb-3 max-h-32 overflow-auto rounded-[var(--ds-radius)] bg-muted px-3 py-2 font-code text-[12px] whitespace-pre-wrap [overflow-wrap:anywhere]" data-testid="quoted">{c.quote}</pre>{/if}
		{#if refused}
			<p class="px-4 text-muted-foreground" role="status">{refused}</p>
		{:else}
			{#if !c.replyTo && c.line}
				<div class="{phone.btns} px-4 pb-3">
					<button type="button" class={phone.btn('default', true)} disabled={!canWiden(c, 'above')} onclick={() => widen(c, 'above')}>+ line above</button>
					<button type="button" class={phone.btn('default', true)} disabled={!canWiden(c, 'below')} onclick={() => widen(c, 'below')}>+ line below</button>
				</div>
			{/if}
			<PhoneTextField label={c.replyTo ? 'Reply' : 'Comment'} multiline placeholder={c.replyTo ? 'Reply…' : 'Leave a comment'} bind:value={() => c.body, typeText} disabled={comments.sending} />
			<div class="px-4 pt-3">
				{#if c.gone}<p role="status" class="pb-2 text-[14px]">This comment was sent or deleted meanwhile. Adding your text makes a new one.</p>{/if}
				{#if c.elsewhere}
					<div role="status" class="pb-3 text-[14px]" data-testid="elsewhere">
						This comment was changed elsewhere. Saving replaces that text with yours. It says:
						<p class="mt-1 max-h-32 overflow-y-auto rounded-[var(--ds-radius)] bg-muted px-3 py-2 whitespace-pre-wrap [overflow-wrap:anywhere]">{c.elsewhere}</p>
					</div>
				{/if}
				{#if comments.error}<p role="alert" class="pb-2 text-[14px] text-[var(--ds-danger)] [overflow-wrap:anywhere]">{comments.error}</p>{/if}
				<div class={phone.btns}>
					{#if !c.draft && !isLocal()}<button type="button" class={phone.btn()} disabled={!ready} onclick={press(() => postNow(c))}>{c.replyTo ? 'Reply now' : 'Comment now'}</button>{/if}
					<button type="button" class={phone.btn('primary')} disabled={!ready} onclick={press(() => saveDraft(c))}>{c.draft ? 'Save' : 'Add to review'}</button>
				</div>
				{#if c.body.trim() && c.body !== c.was}<button type="button" class="{phone.btn('default', true)} mt-2.5 w-full" onclick={discard}>Discard</button>{/if}
				{#if !c.draft}<p class="pt-2 text-[13px] text-muted-foreground">{isLocal() ? 'Kept with this review: only you see it until you post it to the inbox.' : 'Added to the review, only you see it until you finish it.'}</p>{/if}
			</div>
		{/if}
	{/if}
</PhoneSheet>
