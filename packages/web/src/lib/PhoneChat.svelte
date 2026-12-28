<!-- A chat with pi on the phone: its turns, Stop while it answers, and the message box. The computer's is ChatView. -->
<script lang="ts">
	import type { Snippet } from 'svelte';
	import { PhoneComposer, phone } from '@anvil/design-system';
	import { ChatRun, type ChatOptions } from './chatRun.svelte.ts';
	import ChatTranscript from './ChatTranscript.svelte';

	let { label, after, ...options }: ChatOptions & { label: string; after?: Snippet } = $props();

	const run = new ChatRun(() => options);
	/** The turns are drawn as on the computer: what is tapped in them grows to a thumb's size. */
	const thumbs = '[&_button]:min-h-11 [&_button]:min-w-11 [&_summary]:py-3.5 [&_summary]:[overflow-wrap:anywhere]';
</script>

<div class="flex min-h-0 flex-1 flex-col">
	<div class="flex min-h-0 flex-1 flex-col gap-2 px-4 py-3 font-sans text-[15px] leading-[1.5] {thumbs}"><ChatTranscript {run} {after} /></div>
	{#if run.running}
		<div class="flex flex-none items-center gap-3 border-t border-border px-4 py-1.5">
			<p class="min-w-0 flex-1 font-sans text-[14px] text-muted-foreground">Answering. Your next question can wait here.</p>
			<button type="button" class={phone.btn('danger', true)} onclick={run.stop}>Stop</button>
		</div>
	{/if}
	<PhoneComposer {label} bind:value={run.draft} blocked={run.running || !run.chat} onsend={() => run.send()} />
</div>
