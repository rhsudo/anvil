<!--
	A saved issue's title and text, edited in place (EditIssue). The draft is its own copy, so a live update of the page
	doesn't replace it. The page shows the change when the server records it (WatchIssue).
-->
<script lang="ts">
	import { untrack } from 'svelte';
	import { ConnectError } from '@connectrpc/connect';
	import { btn, TextField } from '@anvil/design-system';
	import { issue as issues } from './api.ts';
	import Editor from './Editor.svelte';
	import type { Issue } from '../client/anvil/v1/issue_pb.ts';

	let { issue, onclose }: { issue: Issue; onclose: () => void } = $props();

	const was = untrack(() => ({ id: issue.id, title: issue.title, body: issue.body }));
	let title = $state(was.title);
	let body = $state(was.body);
	let busy = $state(false);
	let error = $state('');

	async function save() {
		if (busy || !title.trim()) return;
		busy = true;
		error = '';
		try {
			// Only what the reader changed: the rest may have changed elsewhere since.
			await issues.editIssue({ id: was.id, title: title === was.title ? undefined : title, body: body === was.body ? undefined : body });
			onclose();
		} catch (e) {
			error = ConnectError.from(e).rawMessage;
		} finally {
			busy = false;
		}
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
	<TextField bind:value={title} label="Title" />
	<Editor bind:value={body} label="Text" height={360} onsave={save} oncancel={onclose} />
	{#if error}<p role="alert" class="m-0 text-[var(--ds-danger)]">{error}</p>{/if}
	<div class="flex gap-2">
		<button type="submit" class={btn('primary')} disabled={busy || !title.trim()}>Save</button>
		<button type="button" class={btn('ghost')} onclick={onclose}>Cancel</button>
	</div>
</form>
