<!--
	pi's work on a guide as a plain log: what it thinks, reads and writes, in monospace, in a box of fixed height that
	follows the end (scroll up to read back; it follows again once you are back at the end). The prompt shows as one line.
	`fill`: the box takes its container's height instead (a run in progress, alone on the page). `flush`: square, edge to
	edge, and its height dragged by the reader (the finished guide's own section).
-->
<script lang="ts">
	import { ConnectError } from '@connectrpc/connect';
	import { agent } from './api.ts';
	import { perFrame } from './perFrame.ts';
	import type { ChatEvent, Turn } from '../client/anvil/v1/agent_pb.ts';

	/** `model`: reopen the saved session (pi has ended) with it before reading. `prompt`: what a long prompt is called. */
	let {
		chatId,
		model = '',
		fill = false,
		flush = false,
		prompt = 'the pull request'
	}: { chatId: string; model?: string; fill?: boolean; flush?: boolean; prompt?: string } = $props();

	type Kind = 'sent' | 'thinking' | 'tool' | 'text' | 'error';
	let entries = $state<{ kind: Kind; text: string }[]>([]);
	let watchError = $state('');
	let box = $state<HTMLElement>();
	let read = $state(false);
	let following = true;

	/** A message to pi: short ones in full, a long prompt as its size. */
	const sent = (text: string) => (text.length > 300 ? `Sent ${prompt} to pi (${text.split('\n').length} lines)` : text);
	/** A tool call: its name and the path or pattern it was given. */
	function tool(name: string, args: string) {
		try {
			const a = JSON.parse(args) as { path?: string; pattern?: string };
			return `${name} ${a.path ?? a.pattern ?? ''}`.trim();
		} catch {
			return name;
		}
	}
	function add(kind: Kind, text: string) {
		const last = entries[entries.length - 1];
		if (last?.kind === kind && (kind === 'thinking' || kind === 'text')) last.text += text;
		else entries.push({ kind, text });
	}
	function fromHistory(turns: Turn[]) {
		entries = [];
		for (const t of turns) {
			if (t.user) add('sent', sent(t.text));
			else {
				if (t.thinking) add('thinking', t.thinking);
				for (const x of t.tools) add('tool', tool(x.name, x.argsJson));
				if (t.text) add('text', t.text);
				if (t.error) add('error', t.error);
			}
		}
	}
	function apply(e: ChatEvent) {
		const k = e.kind;
		if (k.case === 'userMessage') add('sent', sent(k.value));
		else if (k.case === 'thinkingDelta') add('thinking', k.value);
		else if (k.case === 'textDelta') add('text', k.value);
		else if (k.case === 'toolCall') add('tool', tool(k.value.name, k.value.argsJson));
		else if (k.case === 'error') add('error', k.value.message);
	}

	$effect(() => {
		const abort = new AbortController();
		const arriving = perFrame<ChatEvent>((events) => events.forEach(apply));
		watchError = '';
		void (async () => {
			try {
				if (model) await agent.openChat({ chatId, model, thinking: '' });
				for await (const r of agent.watchChat({ chatId }, { signal: abort.signal })) {
					if (abort.signal.aborted) return;
					if (r.event) arriving.push(r.event);
					else {
						arriving.drop();
						fromHistory(r.history);
						read = true;
					}
				}
			} catch (e) {
				if (!abort.signal.aborted) watchError = ConnectError.from(e).rawMessage;
			}
		})();
		return () => {
			abort.abort();
			arriving.drop();
		};
	});

	// Follow the end while the reader is there.
	$effect(() => {
		void entries.reduce((n, e) => n + e.text.length, 0);
		if (box && following) box.scrollTop = box.scrollHeight;
	});
	const style: Record<Kind, string> = {
		sent: 'text-muted-foreground before:content-["›_"]',
		thinking: 'text-muted-foreground/70 italic',
		tool: 'text-muted-foreground before:content-["⏵_"]',
		text: 'text-foreground',
		error: 'text-[var(--ds-danger)]'
	};
</script>

<!-- The text scrolls in a box laid over this one: in the page's flow, each flex and grid box around it lays out the whole
     text again for every line that comes in. -->
<div class="relative overflow-hidden {fill ? 'min-h-0 flex-1' : 'h-64'} {flush ? 'min-h-24 resize-y border-t border-border/40' : 'rounded-md border'} bg-muted/30">
	<div
		bind:this={box}
		onscroll={() => box && (following = box.scrollHeight - box.scrollTop - box.clientHeight < 24)}
		class="absolute inset-0 {flush ? 'px-6' : 'px-3'} overflow-x-hidden overflow-y-auto py-2 font-code text-[11.5px] leading-relaxed"
		data-testid="pi-log"
	>
		{#if watchError}<p role="alert" class="text-[var(--ds-danger)]">{watchError}</p>{/if}
		{#if read && !entries.length}<p class="text-muted-foreground">pi's record of this guide is empty.</p>{/if}
		{#each entries as e, i (i)}
			<p class="whitespace-pre-wrap [overflow-wrap:anywhere] {style[e.kind]}">{e.text.trim()}</p>
		{/each}
	</div>
</div>
