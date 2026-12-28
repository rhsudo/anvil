<!--
	A saved issue's title and text, edited in place (EditIssue). The draft is its own copy, so a live update of the page
	doesn't replace it. The page shows the change when the server records it (WatchIssue).
-->
<script lang="ts">
	import { untrack } from 'svelte';
	import { btn, TextField } from '@anvil/design-system';
	import Editor from './Editor.svelte';
	import { IssueEditing } from './issue-page/edit.svelte.ts';
	import type { Issue } from '../client/anvil/v1/issue_pb.ts';

	let { issue, onclose }: { issue: Issue; onclose: () => void } = $props();

	const draft = new IssueEditing(untrack(() => issue));
	async function save() {
		if (await draft.save()) onclose();
	}
</script>

<form
	class="flex flex-col gap-3"
	aria-label="Edit issue"
	onsubmit={(e) => {
		e.preventDefault();
		void save();
	}}
>
	<TextField bind:value={draft.title} label="Title" />
	<Editor bind:value={draft.body} label="Text" height={360} onsave={save} oncancel={onclose} />
	{#if draft.error}<p role="alert" class="m-0 text-[var(--ds-danger)]">{draft.error}</p>{/if}
	<div class="flex gap-2">
		<button type="submit" class={btn('primary')} disabled={!draft.ready}>Save</button>
		<button type="button" class={btn('ghost')} onclick={onclose}>Cancel</button>
	</div>
</form>
