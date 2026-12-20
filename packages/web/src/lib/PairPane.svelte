<script lang="ts">
	import { tick } from 'svelte';
	import { Banner, EmptyState, Spinner, btn, input } from '@anvil/design-system';
	import { PairRole, type PairTurn } from '../client/anvil/v1/pair_pb.ts';
	import { pair } from './api.ts';
	import { pairAvailable } from './mode.svelte.ts';
	import ConversationView from './ConversationView.svelte';
	import PairAnswer from './PairAnswer.svelte';
	import { askPair, focusTurn, pairFor, pairState, searchPairArchive, stopPair, watchPair, type PairFocus } from './pairState.svelte.ts';
	import { folderName, openPair } from './terminals.svelte.ts';

	let { repo }: { repo: string } = $props();

	let historyQuery = $state('');
	let paneEl: HTMLElement | undefined = $state();
	let lastFocus: PairFocus | null = null;
	const repoState = $derived(pairFor(repo));
	const archive = $derived(pairState.archive);

	$effect(() => {
		if (!pairAvailable() || !repo) return;
		const abort = new AbortController();
		void watchPair(repo, pair, abort.signal);
		return () => abort.abort();
	});

	$effect(() => {
		const focus = pairState.focus;
		if (!focus || focus.repo !== repo || !repoState.loaded) return;
		if (!repoState.turns.some((turn) => turn.id === focus.turnId)) return;
		if (lastFocus === focus) return;
		lastFocus = focus;
		void tick().then(() => scrollToTurn(focus.turnId));
	});

	/** Scrolls the focused turn to the top of the conversation box only. */
	function scrollToTurn(turnId: string) {
		const el = paneEl?.querySelector(`[data-turn-id="${CSS.escape(turnId)}"]`);
		if (!(el instanceof HTMLElement)) return;
		let box = el.parentElement;
		while (box && box !== paneEl) {
			if (/(auto|scroll)/.test(getComputedStyle(box).overflowY)) break;
			box = box.parentElement;
		}
		if (!box || box === paneEl) {
			el.scrollIntoView({ block: 'start' });
			return;
		}
		box.scrollTop += el.getBoundingClientRect().top - box.getBoundingClientRect().top;
	}

	function openHit(path: string, turnId: string) {
		focusTurn(path, turnId);
		openPair(path);
	}

	const isFocused = (turn: PairTurn) => pairState.focus?.repo === repo && pairState.focus.turnId === turn.id;
</script>

{#if pairAvailable()}
	<section bind:this={paneEl} class="flex min-h-0 flex-1 flex-col gap-2 p-3" data-testid="pair-pane" aria-label="Pair">
		<form
			class="flex flex-none items-center gap-2"
			onsubmit={(e) => {
				e.preventDefault();
				void searchPairArchive(historyQuery, pair);
			}}
		>
			<input
				class="{input} flex-1"
				type="search"
				aria-label="Search Pair history"
				placeholder="Search Pair history across all repositories"
				bind:value={historyQuery}
			/>
			<button type="submit" class={btn('primary')} disabled={archive.loading}>Search</button>
		</form>
		{#if archive.loading}
			<p class="m-0 flex items-center gap-2 text-[length:var(--type-caption)] text-muted-foreground" role="status">
				<Spinner label="Searching Pair history" />
				Searching history…
			</p>
		{/if}
		{#if archive.error}<Banner tone="danger" icon="alert">{archive.error}</Banner>{/if}
		{#if !archive.loading && archive.searched && !archive.error}
			{#if archive.hits.length}
				<ul class="m-0 flex max-h-48 flex-none list-none flex-col gap-1 overflow-auto p-0" aria-label="Pair history" data-testid="pair-history">
					{#each archive.hits as hit, i (i)}
						<li>
							<button
								type="button"
								class="flex w-full flex-col gap-0.5 rounded-[var(--ds-radius)] border border-border bg-card p-2 text-left hover:bg-muted"
								data-testid="pair-history-hit"
								onclick={() => openHit(hit.path, hit.turnId)}
							>
								<span class="font-mono text-[11px] text-muted-foreground" title={hit.path}>{folderName(hit.path)}</span>
								<span class="font-sans text-[13px] whitespace-pre-wrap [overflow-wrap:anywhere]">{hit.snippet}</span>
							</button>
						</li>
					{/each}
				</ul>
			{:else}
				<p class="m-0 text-[length:var(--type-caption)] text-muted-foreground" data-testid="pair-history-empty">No Pair history matches “{archive.query}”.</p>
			{/if}
		{/if}
		{#if repoState.actionError}<Banner tone="danger" icon="alert">{repoState.actionError}</Banner>{/if}
		{#if repoState.streamError}<Banner tone="danger" icon="alert">{repoState.streamError}</Banner>{/if}
		<ConversationView
			turns={repoState.turns}
			loading={repoState.running || repoState.asking}
			label="Pair conversation"
			inputLabel="Ask Pair"
			placeholder="Ask a short question"
			submitLabel="Ask"
			onsubmit={(text: string) => askPair(repo, text, [], pair)}
		>
			{#snippet render(turn: PairTurn)}
				<div class="flex flex-col gap-2" data-turn-id={turn.id} data-focused={isFocused(turn) ? 'true' : undefined}>
					{#if turn.role === PairRole.READER}
						<p
							class="m-0 max-w-[85%] self-end rounded-xl bg-muted px-3 py-2.5 font-sans text-[14px] whitespace-pre-wrap [overflow-wrap:anywhere]"
						>
							{turn.text}
						</p>
						{#if turn.attachments.length}
							<div class="flex max-w-[85%] flex-col gap-2 self-end">
								{#each turn.attachments as attachment, j (j)}
									<div class="rounded-[var(--ds-radius)] border border-border bg-card p-2" data-testid="pair-attachment">
										<div class="font-mono text-[12px]">
											{attachment.path}{#if attachment.startLine > 0}<span class="text-muted-foreground"> · lines {attachment.startLine}{#if attachment.endLine > 0}–{attachment.endLine}{/if}</span>{/if}
										</div>
										{#if attachment.text}
											<pre class="m-0 mt-1 overflow-auto rounded border border-border bg-muted/40 p-2 font-mono text-[12px] whitespace-pre-wrap">{attachment.text}</pre>
										{/if}
									</div>
								{/each}
							</div>
						{/if}
					{:else if turn.role === PairRole.PAIR}
						<PairAnswer {turn} stopping={repoState.stopping} onstop={() => stopPair(repo, pair)} />
					{/if}
				</div>
			{/snippet}
			{#snippet empty()}
				<EmptyState title="Ask Pair" text="Ask a short question. Pair answers from the web and cites the pages it fetched." />
			{/snippet}
		</ConversationView>
	</section>
{/if}
