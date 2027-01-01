<!--
	A chat's turns, styled after the donor's ChatConversation: your messages on the right, replies on the left as they
	stream (rendered once a block finishes), thinking and tool calls folded away; then what waits for pi, and what failed.
	Both layouts draw it; on a phone, its caller grows what is tapped (PhoneChat).
-->
<script lang="ts">
	import { untrack, type Snippet } from 'svelte';
	import { btn } from '@anvil/design-system';
	import type { ChatRun } from './chatRun.svelte.ts';
	import { fences } from './diagrams/fences.ts';
	import { tail } from './tail.ts';

	/** `after`: shown below the turns. */
	let { run, after }: { run: ChatRun; after?: Snippet } = $props();

	/** Back to the end, while the reader is away from it. */
	let toEnd = $state.raw<() => void>();
	// A message just sent is where the reader looks next.
	$effect(() => {
		if (run.sending.length) untrack(() => toEnd?.());
	});

	const caption = 'text-[length:var(--type-caption)] text-muted-foreground';
</script>

<!-- contain-strict: without it each flex box around the list lays out the whole text again for every piece that comes in.
     The list takes its size from its container alone, so that needs a height. -->
<div class="relative flex min-h-0 flex-1 flex-col">
	<ol class="min-h-0 flex-1 space-y-5 overflow-auto contain-strict" aria-label="Conversation" use:tail={(to) => (toEnd = to)} data-testid="transcript">
		{#if !run.chat && !run.watchError}
			<li class="{caption} py-8 text-center" role="status">Opening the chat…</li>
		{:else if run.chat && !run.chat.turns.length}
			<li class="{caption} py-8 text-center">Ask pi anything. Replies stream in here.</li>
		{/if}
		{#each run.chat?.turns ?? [] as turn, i (i)}
			<li class="flex flex-col gap-2 {turn.role === 'user' ? 'items-end' : 'items-start'}" data-role={turn.role} data-state={turn.state} data-testid="turn">
				<!-- pi's steps in a row share one label. -->
				{#if run.chat?.turns[i - 1]?.role !== turn.role}<span class={caption}>{turn.role === 'user' ? 'You' : 'Anvil'}</span>{/if}
				{#if turn.thinking}
					<!-- Open while the step is being written, so the reader sees what pi is weighing; folded once done. -->
					<details class="{caption} max-w-full" open={turn.state === 'streaming'}>
						<summary class="cursor-pointer">Thinking</summary>
						<p class="mt-1 whitespace-pre-wrap" data-testid="thinking">{turn.thinking}</p>
					</details>
				{/if}
				{#if turn.role === 'user' && turn.text.length > 600}
					<!-- A prompt Anvil wrote (an AI review's), folded to a line. -->
					<details class="max-w-[85%] rounded-xl bg-muted px-3 py-2.5">
						<summary class="cursor-pointer {caption}">The prompt ({turn.text.split('\n').length} lines)</summary>
						<p class="mt-2 whitespace-pre-wrap [overflow-wrap:anywhere]">{turn.text}</p>
					</details>
				{:else if turn.role === 'user'}
					<p class="max-w-[85%] rounded-xl bg-muted px-3 py-2.5 whitespace-pre-wrap [overflow-wrap:anywhere]">{turn.text}</p>
				{:else if turn.html || turn.text}
					<div class="max-w-full min-w-0 [overflow-wrap:anywhere]" data-testid="answer">
						{#if turn.html}
							<!-- eslint-disable-next-line svelte/no-at-html-tags -- sanitized on the server (crates/core/src/markdown.rs) -->
							<div {@attach fences} class="anvil-markdown">{@html turn.html}</div>
						{/if}
						{#if turn.text}<p class="whitespace-pre-wrap">{turn.text}</p>{/if}
					</div>
				{/if}
				<!-- A step reads as pi wrote it: thinking, text, then its calls. -->
				{#each turn.tools as tool (tool.id)}
					<details class="{caption} max-w-full" data-testid="tool">
						<summary class="cursor-pointer font-mono">{tool.name} {tool.args}{tool.result === undefined ? ' …' : ''}</summary>
						{#if tool.result !== undefined}
							<pre class="mt-1 max-h-60 overflow-auto rounded-md bg-muted p-2 font-code {tool.isError ? 'text-[var(--ds-danger)]' : ''}">{tool.result}</pre>
						{/if}
					</details>
				{/each}
				{#if turn.state === 'streaming'}
					<span class={caption} role="status">{turn.html || turn.text ? 'Answering…' : 'Thinking…'}</span>
				{:else if turn.state === 'failed'}
					<p role="alert" class="text-[length:var(--type-caption)] text-[var(--ds-danger)]">Answer interrupted. {turn.error}</p>
				{:else if turn.state === 'stopped'}
					<span class={caption}>Answer stopped.</span>
				{/if}
			</li>
		{/each}
	</ol>
	{#if toEnd && run.chat?.turns.length}
		<button type="button" class="{btn('secondary')} absolute bottom-2 left-1/2 -translate-x-1/2 shadow-md" onclick={toEnd}>Jump to the answer</button>
	{/if}
</div>
{@render after?.()}
{#if run.chat?.waiting !== undefined}
	<p class={caption} role="status">
		Waiting for the model…{run.chat.waiting ? ` (${run.chat.waiting} ahead)` : ' (next)'}
	</p>
{/if}
{#if run.chat?.queue.steering.length || run.chat?.queue.followUp.length || run.sending.length}
	<ul class="flex flex-col gap-1 {caption}" aria-label="Waiting for pi" data-testid="queue">
		{#each run.sending as m (m.id)}
			<li class={m.state === 'failed' ? 'text-[var(--ds-danger)]' : ''} role={m.state === 'failed' ? 'alert' : undefined}>
				{m.state === 'failed' ? `Not sent: ${m.error}` : 'Sending'} · {m.text}
			</li>
		{/each}
		{#each run.chat?.queue.steering ?? [] as text, i (i)}<li>Steers the reply next · {text}</li>{/each}
		{#each run.chat?.queue.followUp ?? [] as text, i (i)}<li>After the reply · {text}</li>{/each}
	</ul>
{/if}
{#if run.watchError}
	<p role="alert" class="text-[length:var(--type-caption)] text-[var(--ds-danger)]">
		{run.watchError}
		<button type="button" class="underline" onclick={run.watch}>Retry</button>
	</p>
{/if}
{#if run.stopError}<p role="alert" class="text-[length:var(--type-caption)] text-[var(--ds-danger)]">{run.stopError}</p>{/if}
