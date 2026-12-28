<script lang="ts">
	import Editor from './Editor.svelte';
	// The Changes tab's review controls: the form that finishes a review (changes/finish.svelte.ts), and the switch for the
	// threads whose line left the diff, which have nowhere to sit in it (listed by the page).
	import type { Finish } from '#lib/changes/finish.svelte.ts';
	import { comments, outdatedThreads } from '#lib/comments.svelte.ts';
	import { btn } from '@anvil/design-system';

	let { finish }: { finish: Finish } = $props();
	const { drafts, notice } = $derived(finish);
	const outdated = $derived(outdatedThreads());
</script>

<div class="relative flex items-center gap-2">
	{#if notice}<span class="text-[length:var(--type-caption)] text-muted-foreground" role="status">{notice}</span>{/if}
	{#if outdated.length}
		<button type="button" class={btn('ghost')} aria-expanded={comments.showOutdated} onclick={() => (comments.showOutdated = !comments.showOutdated)}
			>Comments not on this diff ({outdated.length})</button
		>
	{/if}
	<button type="button" class={btn()} aria-expanded={finish.open} disabled={!finish.can} onclick={finish.toggle} data-testid="review-button"
		>Review{drafts ? ` · ${drafts} ${drafts === 1 ? 'draft' : 'drafts'}` : ''}</button
	>
	{#if finish.open}
		<form
			class="absolute top-full right-0 z-30 mt-1 flex w-[28rem] flex-col gap-2 rounded-md border bg-background p-3 shadow-lg"
			data-testid="review-panel"
			onsubmit={(e) => {
				e.preventDefault();
				void finish.submit();
			}}
		>
			<Editor bind:value={finish.body} label="Review summary" placeholder="Leave a comment" height={110} readonly={comments.sending} />
			<fieldset class="flex flex-col gap-1 text-[length:var(--type-control)]">
				<legend class="sr-only">Review action</legend>
				{#each finish.verdicts as e (e.id)}
					<label class="flex items-baseline gap-2 {e.blocked ? 'opacity-50' : ''}" title={e.title}>
						<input type="radio" name="event" value={e.id} bind:group={finish.event} disabled={e.blocked} />
						<span class="font-medium">{e.label}</span>
						<span class="text-[length:var(--type-caption)] text-muted-foreground">{e.hint}</span>
					</label>
				{/each}
			</fieldset>
			{#if comments.error}<p class="text-[length:var(--type-caption)] text-[var(--ds-danger)]" role="alert">{comments.error}</p>{/if}
			<div class="flex items-center gap-2">
				<span class="text-[length:var(--type-caption)] text-muted-foreground"
					>{finish.sends}</span
				>
				<button type="button" class="{btn('ghost')} ml-auto" onclick={() => (finish.open = false)}>Cancel</button>
				<button type="submit" class={btn('primary')} disabled={!finish.ready}>Submit review</button>
			</div>
		</form>
	{/if}
</div>
