<script lang="ts">
	// The Changes tab's review controls (the donor's SubmitReviewDialog): the drafts waiting, and a review with them —
	// Approve, Request changes or Comment. Forgejo takes only comments on your own PR. Beside it, the switch for the
	// threads whose line left the diff, which have nowhere to sit in it (listed by the page).
	import { comments, outdatedThreads, submitReview } from '#lib/comments.svelte.ts';
	import { btn } from '@anvil/design-system';
	import { ghost, primary } from '#lib/ui.ts';

	let panel = $state(false);
	let event = $state('comment');
	let body = $state('');
	let notice = $state('');
	const data = $derived(comments.data);
	const drafts = $derived(data?.drafts.length ?? 0);
	const outdated = $derived(outdatedThreads());
	const own = $derived(!!data?.isAuthor);
	const events = [
		{ id: 'comment', label: 'Comment', hint: 'Feedback without a verdict.' },
		{ id: 'approve', label: 'Approve', hint: 'Approve these changes.' },
		{ id: 'request-changes', label: 'Request changes', hint: 'Changes are needed before merging.' }
	];
	const ready = $derived(!comments.busy && (event === 'approve' || !!body.trim() || drafts > 0));

	async function submit() {
		const r = await submitReview(event, body);
		if (!r) return;
		notice = r.folded ? `Review posted. ${r.folded} ${r.folded === 1 ? 'comment' : 'comments'} not on the diff went into its text.` : 'Review posted.';
		body = '';
		panel = false;
	}
</script>

<div class="relative flex items-center gap-2">
	{#if notice}<span class="text-[length:var(--type-caption)] text-muted-foreground" role="status">{notice}</span>{/if}
	{#if outdated.length}
		<button type="button" class={btn('ghost')} aria-expanded={comments.showOutdated} onclick={() => (comments.showOutdated = !comments.showOutdated)}
			>Comments not on this diff ({outdated.length})</button
		>
	{/if}
	<button type="button" class={btn()} aria-expanded={panel} disabled={!data?.open} onclick={() => ((panel = !panel), (notice = ''))} data-testid="review-button"
		>Review{drafts ? ` · ${drafts} ${drafts === 1 ? 'draft' : 'drafts'}` : ''}</button
	>
	{#if panel}
		<form
			class="absolute top-full right-0 z-30 mt-1 flex w-[28rem] flex-col gap-2 rounded-md border bg-background p-3 shadow-lg"
			data-testid="review-panel"
			onsubmit={(e) => {
				e.preventDefault();
				if (ready) void submit();
			}}
		>
			<textarea
				class="min-h-24 w-full resize-y rounded-md border border-input bg-background px-2.5 py-1.5 text-[length:var(--type-control)] focus-visible:outline-2 focus-visible:outline-ring"
				aria-label="Review summary"
				placeholder="Leave a comment"
				bind:value={body}
			></textarea>
			<fieldset class="flex flex-col gap-1 text-[length:var(--type-control)]">
				<legend class="sr-only">Review action</legend>
				{#each events as e (e.id)}
					{@const blocked = own && e.id !== 'comment'}
					<label class="flex items-baseline gap-2 {blocked ? 'opacity-50' : ''}" title={blocked ? 'Forgejo takes only comments on your own PR.' : e.hint}>
						<input type="radio" name="event" value={e.id} bind:group={event} disabled={blocked} />
						<span class="font-medium">{e.label}</span>
						<span class="text-[length:var(--type-caption)] text-muted-foreground">{blocked ? 'Not on your own PR' : e.hint}</span>
					</label>
				{/each}
			</fieldset>
			{#if comments.error}<p class="text-[length:var(--type-caption)] text-destructive" role="alert">{comments.error}</p>{/if}
			<div class="flex items-center gap-2">
				<span class="text-[length:var(--type-caption)] text-muted-foreground"
					>{drafts ? `Sends ${drafts} ${drafts === 1 ? 'draft' : 'drafts'}.` : 'No drafts.'}</span
				>
				<button type="button" class="{ghost} ml-auto" onclick={() => (panel = false)}>Cancel</button>
				<button type="submit" class={primary} disabled={!ready}>Submit review</button>
			</div>
		</form>
	{/if}
</div>
