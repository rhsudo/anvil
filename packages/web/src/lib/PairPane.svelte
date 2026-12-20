<!--
	Pair's pane: the repository's pi chat as it runs (thinking, tool calls, the answer rendered), the model it runs
	and Clear to start afresh. Questions go through PairService (its budget, sources and token); the chat is read with
	the shared ChatView. The last answer's fetched sources, or its Unsourced flag, show below the conversation.
-->
<script lang="ts">
	import { untrack } from 'svelte';
	import { Banner, SelectField, btn } from '@anvil/design-system';
	import { PairRole, PairTurnState } from '../client/anvil/v1/pair_pb.ts';
	import { pair } from './api.ts';
	import { ai, loadAi } from './ai.svelte.ts';
	import { pairAvailable } from './mode.svelte.ts';
	import ChatView from './ChatView.svelte';
	import { askPair, clearPair, openPairChat, pairFor, readPair, settlePair, stopPair } from './pairState.svelte.ts';

	let { repo }: { repo: string } = $props();

	const repoState = $derived(pairFor(repo));
	/** The model the next answer runs: OpenPair's answer, then the reader's pick. */
	let model = $state('');
	/** The chat as last opened; a new key remounts the conversation (a model change or Clear reopens pi). */
	let opened = $state<{ chatId: string; key: number } | undefined>();
	let opens = 0;
	/** pi is writing a reply in the chat. */
	let chatRunning = $state(false);
	const busy = $derived(chatRunning || repoState.running || repoState.asking);

	const answer = $derived(repoState.turns.findLast((t) => t.role === PairRole.PAIR));
	const done = $derived(answer?.state === PairTurnState.DONE ? answer : undefined);
	const models = $derived.by(() => {
		const listed = ai.models.map((m) => ({ value: m.id, label: m.id }));
		return model && !listed.some((m) => m.value === model) ? [{ value: model, label: model }, ...listed] : listed;
	});

	async function open(pick: string) {
		const r = await openPairChat(repo, pick, pair);
		if (!r) return;
		model = r.model;
		opened = { chatId: r.chatId, key: ++opens };
	}

	async function clear() {
		if (!(await clearPair(repo, pair))) return;
		await readPair(repo, pair);
		await open(model);
	}

	async function ask(text: string) {
		await askPair(repo, text, [], pair, model);
		// Until pi starts (then its end reads the answer), or the answer ended before it did (a refusal to start).
		if (!repoState.actionError) await settlePair(repo, pair, (running) => !running || chatRunning);
	}

	async function stop() {
		await stopPair(repo, pair);
		await settlePair(repo, pair);
	}

	/** pi started or ended a reply: once it ends, Pair's answer turn (its sources) is read. */
	function onrunning(running: boolean) {
		const ended = chatRunning && !running;
		chatRunning = running;
		if (ended) void settlePair(repo, pair);
	}

	$effect(() => {
		if (!pairAvailable() || !repo) return;
		untrack(() => {
			opened = undefined;
			model = '';
			chatRunning = false;
			void loadAi();
			void readPair(repo, pair);
			// Refused only while an answer runs on settings the chat no longer has: open once it ends.
			void open('').then(async () => {
				if (opened) return;
				await settlePair(repo, pair);
				await open('');
			});
		});
	});
</script>

{#if pairAvailable()}
	<section class="flex min-h-0 flex-1 flex-col gap-2 p-3" data-testid="pair-pane" aria-label="Pair">
		<div class="flex flex-none items-center gap-2">
			<div class="min-w-0 flex-1">
				<SelectField
					ariaLabel="Pair model"
					compact
					bind:value={model}
					options={models}
					disabled={busy || !models.length}
					onchange={(v: string) => void open(v)}
				/>
			</div>
			<button type="button" class={btn()} disabled={busy || repoState.clearing} onclick={() => void clear()}>Clear</button>
		</div>
		{#if repoState.actionError}<Banner tone="danger" icon="alert">{repoState.actionError}</Banner>{/if}
		{#if repoState.streamError}<Banner tone="danger" icon="alert">{repoState.streamError}</Banner>{/if}
		{#if repoState.error}<Banner tone="danger" icon="alert">{repoState.error}</Banner>{/if}
		{#if opened}
			{#key opened.key}
				<ChatView chatId={opened.chatId} onsend={ask} onstop={stop} {onrunning}>
					{#snippet after()}
						{#if done?.sources.length}
							<section class="flex flex-none flex-col gap-1" aria-label="Sources" data-testid="pair-sources">
								<h4 class="m-0 text-[12px] font-medium text-muted-foreground">Sources</h4>
								<ol class="m-0 flex list-none flex-col gap-1 p-0">
									{#each done.sources as source, i (i)}
										<li class="flex min-w-0 flex-col">
											<!-- eslint-disable-next-line svelte/no-navigation-without-resolve -- a cited page on the web, outside Anvil -->
											<a href={source.url} target="_blank" rel="noreferrer" class="truncate font-sans text-[13px] text-ring underline underline-offset-2">{source.title || source.url}</a>
											<span class="truncate font-mono text-[11px] text-muted-foreground">{source.url}</span>
										</li>
									{/each}
								</ol>
							</section>
						{/if}
						{#if done?.unsourced}
							<span data-testid="pair-unsourced" class="flex-none self-start rounded-full border border-[var(--ds-warning)] px-2 text-[length:var(--type-caption)] text-[var(--ds-warning)]">Unsourced</span>
						{/if}
					{/snippet}
				</ChatView>
			{/key}
		{/if}
	</section>
{/if}
