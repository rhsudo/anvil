<!--
	One of the reader's comments not sent yet, on a phone (the desktop's DraftView): theirs, or an AI review's finding with its
	severity, its lines and its reasoning. `away` from its line, it says where it is.
-->
<script lang="ts">
	import { phone, press } from '@anvil/design-system';
	import { comments, deleteDraft, edit, intoText, isLocal, postToInbox } from '#lib/comments.svelte.ts';
	import { assistant } from '#lib/mode.svelte.ts';
	import type { ReviewDraft } from '../client/anvil/v1/pr_pb.ts';

	let { draft, away = false }: { draft: ReviewDraft; away?: boolean } = $props();

	const about = $derived(
		[
			isLocal() ? 'You · Kept with this review' : 'You · not sent yet',
			draft.severity.replace('_', ' '),
			draft.ai && assistant() && 'AI review',
			draft.startLine && draft.startLine < draft.line && `Lines ${draft.startLine}–${draft.line}`,
			intoText(draft) && 'Goes into the review’s text'
		]
			.filter(Boolean)
			.join(' · ')
	);
	let error = $state('');
	async function remove() {
		error = '';
		if (!(await deleteDraft(draft.id))) error = comments.error;
	}
	let posting = $state(false);
	async function post() {
		error = '';
		posting = true;
		if (!(await postToInbox(draft))) error = comments.error;
		posting = false;
	}
	const quiet = 'text-[13px] text-muted-foreground';
</script>

<div class="{phone.card()} flex flex-col gap-2 border-dashed" data-testid="unsent">
	<p class={quiet}>{about}</p>
	{#if away && draft.path}<p class="{quiet} [overflow-wrap:anywhere]"><code class="font-mono">{draft.path}{draft.line ? `:${draft.line}` : ''}{draft.side === 'before' ? ' (old)' : ''}</code></p>{/if}
	<p class="whitespace-pre-wrap [overflow-wrap:anywhere]">{draft.body}</p>
	{#if draft.reasoning}
		<details class={quiet}>
			<summary class="flex min-h-11 cursor-pointer items-center">Reasoning</summary>
			<p class="whitespace-pre-wrap [overflow-wrap:anywhere]">{draft.reasoning}</p>
		</details>
	{/if}
	{#if error}<p role="alert" class="text-[14px] text-[var(--ds-danger)] [overflow-wrap:anywhere]">{error}</p>{/if}
	<div class="flex flex-wrap gap-2">
		<button type="button" class={phone.btn('default', true)} disabled={posting} onclick={() => edit(draft)}>Edit</button>
		<button type="button" class={phone.btn('default', true)} disabled={comments.busy} onclick={press(remove)}>Delete</button>
		{#if isLocal()}<button type="button" class={phone.btn('default', true)} disabled={comments.busy} onclick={press(post)}>{posting ? 'Posting…' : 'Post to inbox'}</button>{/if}
	</div>
</div>
