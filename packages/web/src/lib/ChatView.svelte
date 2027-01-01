<!--
	A chat with pi, styled after the donor's ChatConversation and ChatComposer. While pi answers, a message steers the reply
	(pi takes it in before its next step) or follows up once it finishes; both are pi's own.
-->
<script lang="ts">
	import type { Snippet } from 'svelte';
	import { btn } from '@anvil/design-system';
	import { ChatRun, type ChatOptions } from './chatRun.svelte.ts';
	import ChatTranscript from './ChatTranscript.svelte';
	import Editor from './Editor.svelte';

	/** `readonly`: no message box (a finished AI review's run, shown as it went). `after`: shown below the transcript. */
	let { chatId, model = '', readonly = false, onsend, onstop, onrunning, answered, after }: ChatOptions & { readonly?: boolean; after?: Snippet } = $props();

	const run = new ChatRun(() => ({ chatId, model, onsend, onstop, onrunning, answered }));
</script>

<div class="flex min-h-0 flex-1 flex-col gap-3">
	<ChatTranscript {run} {after} />
	{#if readonly}{:else}<form
		class="flex items-end gap-2"
		onsubmit={(e) => {
		e.preventDefault();
		run.send();
	}}
	>
		<div class="min-w-0 flex-1">
			<Editor
				bind:value={run.draft}
				label="Message"
				placeholder={run.running && !onsend ? 'Steer pi (Enter), or follow up after it finishes' : 'Message pi (Enter sends, Shift+Enter for a new line)'}
				height={72}
				autofocus={false}
				enterSends
				onsave={() => run.chat && run.send()}
			/>
		</div>
		{#if run.running && onsend}
			<button type="button" class={btn()} onclick={run.stop}>Stop</button>
		{:else if run.running}
			<button type="submit" class={btn('primary')} disabled={!run.draft.trim()} title="pi takes it in before its next step">Steer</button>
			<button type="button" class={btn()} disabled={!run.draft.trim()} onclick={() => run.send(true)} title="pi takes it in once it finishes">Follow up</button>
			<button type="button" class={btn()} onclick={run.stop}>Stop</button>
		{:else}
			<button type="submit" class={btn('primary')} disabled={!run.draft.trim() || !run.chat}>Send</button>
		{/if}
	</form>{/if}
</div>
