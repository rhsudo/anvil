<!--
	A chat with pi, styled after the donor's ChatConversation and ChatComposer: your messages on the right, replies on
	the left as they stream (rendered once a block finishes), thinking and tool calls folded away. While pi answers, a
	message steers the reply (pi takes it in before its next step) or follows up once it finishes; both are pi's own.
-->
<script lang="ts" module>
	/** Unsent text per chat, so a remount (the console's layout changes when a session starts) keeps what was typed. */
	const drafts: Record<string, string> = {};
</script>

<script lang="ts">
	import Editor from './Editor.svelte';
	import { fences } from './diagrams/fences.ts';
	import { onMount, untrack, type Snippet } from 'svelte';
	import { ConnectError } from '@connectrpc/connect';
	import { agent } from './api.ts';
	import { apply, fromHistory, type Chat } from './chat.svelte.ts';
	import { startRequest } from './optimistic.ts';
	import { tail } from './tail.ts';
	import { btn } from '@anvil/design-system';

	/** `model`: reopen the saved session (pi has ended) with it before reading. `readonly`: no message box (a finished
	 * AI review's run, shown as it went). `onsend`/`onstop`: a caller that owns the chat (Pair) sends and stops through
	 * its own service; while pi answers there is no steer or follow-up then, only Stop. `onrunning`: told each time pi
	 * starts or ends a reply. `after`: shown below the transcript. */
	let {
		chatId,
		model = '',
		readonly = false,
		onsend,
		onstop,
		onrunning,
		after
	}: {
		chatId: string;
		model?: string;
		readonly?: boolean;
		onsend?: (text: string) => Promise<void>;
		onstop?: () => Promise<void>;
		onrunning?: (running: boolean) => void;
		after?: Snippet;
	} = $props();

	let chat = $state<Chat | undefined>();
	let watchError = $state('');
	let draft = $state(untrack(() => drafts[chatId]) ?? '');
	$effect(() => {
		if (draft) drafts[chatId] = draft;
		else delete drafts[chatId];
	});
	/** Messages on their way to pi, one request machine each; a failed one shows why, then goes. */
	let sending = $state<{ id: number; text: string; state: 'pending' | 'failed'; error: string }[]>([]);
	let stopError = $state('');
	let next = 0;

	const REWATCH_TRIES = 5;
	const REWATCH_MS = 300;
	let unwatch = () => {};
	function watch() {
		unwatch();
		watchError = '';
		const abort = new AbortController();
		unwatch = () => abort.abort();
		void (async () => {
			// The stream ends cleanly when the server reopens the chat (a new pi on the same id): watch again, and only
			// after a few failed tries in a row say so, so a reply on the new pi still shows.
			let failures = 0;
			while (!abort.signal.aborted) {
				try {
					if (model) await agent.openChat({ chatId, model, thinking: '' });
					for await (const r of agent.watchChat({ chatId }, { signal: abort.signal })) {
						failures = 0;
						if (!r.event) chat = fromHistory(r.history, r.running);
						else if (chat) apply(chat, r.event);
					}
				} catch (e) {
					if (abort.signal.aborted) return;
					if (++failures >= REWATCH_TRIES) {
						watchError = ConnectError.from(e).rawMessage;
						return;
					}
				}
				await new Promise((r) => setTimeout(r, REWATCH_MS));
			}
		})();
	}
	onMount(() => {
		watch();
		return () => unwatch();
	});

	function send(followUp: boolean) {
		const text = draft.trim();
		// A caller's own send has no steer or follow-up: the message waits in the box until pi finishes.
		if (!text || (onsend && running)) return;
		draft = '';
		const id = next++;
		sending.push({ id, text, state: 'pending', error: '' });
		startRequest(
			() => (onsend ? onsend(text) : agent.send({ chatId, text, followUp })),
			(state, error) => {
				const s = sending.find((m) => m.id === id);
				if (s) Object.assign(s, { state, error });
			},
			() => (sending = sending.filter((m) => m.id !== id))
		);
	}

	async function stop() {
		stopError = '';
		try {
			await (onstop ? onstop() : agent.stop({ chatId }));
		} catch (e) {
			stopError = ConnectError.from(e).rawMessage;
		}
	}

	const caption = 'text-[length:var(--type-caption)] text-muted-foreground';
	const running = $derived(chat?.running ?? false);
	$effect(() => onrunning?.(running));
</script>

<div class="flex min-h-0 flex-1 flex-col gap-3">
	<ol class="min-h-0 flex-1 space-y-5 overflow-auto" aria-label="Conversation" use:tail data-testid="transcript">
		{#if !chat && !watchError}
			<li class="{caption} py-8 text-center" role="status">Opening the chat…</li>
		{:else if chat && !chat.turns.length}
			<li class="{caption} py-8 text-center">Ask pi anything. Replies stream in here.</li>
		{/if}
		{#each chat?.turns ?? [] as turn, i (i)}
			<li class="flex flex-col gap-2 {turn.role === 'user' ? 'items-end' : 'items-start'}" data-role={turn.role} data-state={turn.state} data-testid="turn">
				<!-- pi's steps in a row share one label. -->
				{#if chat?.turns[i - 1]?.role !== turn.role}<span class={caption}>{turn.role === 'user' ? 'You' : 'Anvil'}</span>{/if}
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
	{@render after?.()}
	{#if chat?.waiting !== undefined}
		<p class={caption} role="status">
			Waiting for the model…{chat.waiting ? ` (${chat.waiting} ahead)` : ' (next)'}
		</p>
	{/if}
	{#if chat?.queue.steering.length || chat?.queue.followUp.length || sending.length}
		<ul class="flex flex-col gap-1 {caption}" aria-label="Waiting for pi" data-testid="queue">
			{#each sending as m (m.id)}
				<li class={m.state === 'failed' ? 'text-[var(--ds-danger)]' : ''} role={m.state === 'failed' ? 'alert' : undefined}>
					{m.state === 'failed' ? `Not sent: ${m.error}` : 'Sending'} · {m.text}
				</li>
			{/each}
			{#each chat?.queue.steering ?? [] as text, i (i)}<li>Steers the reply next · {text}</li>{/each}
			{#each chat?.queue.followUp ?? [] as text, i (i)}<li>After the reply · {text}</li>{/each}
		</ul>
	{/if}
	{#if watchError}
		<p role="alert" class="text-[length:var(--type-caption)] text-[var(--ds-danger)]">
			{watchError}
			<button type="button" class="underline" onclick={watch}>Retry</button>
		</p>
	{/if}
	{#if stopError}<p role="alert" class="text-[length:var(--type-caption)] text-[var(--ds-danger)]">{stopError}</p>{/if}
	{#if readonly}{:else}<form
		class="flex items-end gap-2"
		onsubmit={(e) => {
			e.preventDefault();
			send(false);
		}}
	>
		<div class="min-w-0 flex-1">
			<Editor
				bind:value={draft}
				label="Message"
				placeholder={running && !onsend ? 'Steer pi (Enter), or follow up after it finishes' : 'Message pi (Enter sends, Shift+Enter for a new line)'}
				height={72}
				autofocus={false}
				enterSends
				onsave={() => chat && send(false)}
			/>
		</div>
		{#if running && onsend}
			<button type="button" class={btn()} onclick={stop}>Stop</button>
		{:else if running}
			<button type="submit" class={btn('primary')} disabled={!draft.trim()} title="pi takes it in before its next step">Steer</button>
			<button type="button" class={btn()} disabled={!draft.trim()} onclick={() => send(true)} title="pi takes it in once it finishes">Follow up</button>
			<button type="button" class={btn()} onclick={stop}>Stop</button>
		{:else}
			<button type="submit" class={btn('primary')} disabled={!draft.trim() || !chat}>Send</button>
		{/if}
	</form>{/if}
</div>
