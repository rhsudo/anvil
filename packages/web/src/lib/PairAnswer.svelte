<script lang="ts">
	import { Banner, Spinner, btn } from '@anvil/design-system';
	import { PairTurnState, type PairTurn } from '../client/anvil/v1/pair_pb.ts';
	import { answerSegments } from './pairLinks.ts';

	let {
		turn,
		onstop,
		stopping
	}: {
		turn: PairTurn;
		onstop: () => void | Promise<void>;
		stopping: boolean;
	} = $props();

	const segments = $derived(answerSegments(turn.text, turn.links));
</script>

{#if turn.state === PairTurnState.RUNNING}
	<div class="flex items-center gap-2" role="status">
		<p class="m-0 flex items-center gap-2 text-[length:var(--type-caption)] text-muted-foreground">
			<Spinner label="Answering" />
			Answering…
		</p>
		<button type="button" class={btn('ghost')} disabled={stopping} data-testid="pair-stop" onclick={() => void onstop()}>Stop</button>
	</div>
{:else if turn.state === PairTurnState.STOPPED}
	<p class="m-0 text-[length:var(--type-caption)] text-muted-foreground" data-testid="pair-stopped">Answer stopped.</p>
	{#if turn.text.trim()}
		<p class="m-0 max-w-full font-sans text-[14px] leading-[1.5] whitespace-pre-wrap [overflow-wrap:anywhere]">
			{#each segments as segment, i (i)}
				{#if segment.kind === 'text'}
					{segment.text}
				{:else if segment.fetched}
					<!-- eslint-disable-next-line svelte/no-navigation-without-resolve -- a cited page on the web, outside Anvil -->
					<a href={segment.url} target="_blank" rel="noreferrer" data-link-fetched="true" class="text-ring underline underline-offset-2">{segment.label}</a>
				{:else}
					<span class="pair-unfetched" data-link-fetched="false" title="Not fetched for this answer">{segment.label}</span>
				{/if}
			{/each}
		</p>
	{/if}
{:else if turn.state === PairTurnState.ERROR}
	<Banner tone="danger" icon="alert">{turn.text || 'Pair could not answer.'}</Banner>
{:else if turn.state === PairTurnState.DONE}
	<p class="m-0 max-w-full font-sans text-[14px] leading-[1.5] whitespace-pre-wrap [overflow-wrap:anywhere]">
		{#each segments as segment, i (i)}
			{#if segment.kind === 'text'}
				{segment.text}
			{:else if segment.fetched}
				<!-- eslint-disable-next-line svelte/no-navigation-without-resolve -- a cited page on the web, outside Anvil -->
				<a href={segment.url} target="_blank" rel="noreferrer" data-link-fetched="true" class="text-ring underline underline-offset-2">{segment.label}</a>
			{:else}
				<span class="pair-unfetched" data-link-fetched="false" title="Not fetched for this answer">{segment.label}</span>
			{/if}
		{/each}
	</p>
	{#if turn.sources.length}
		<section class="flex flex-col gap-1" aria-label="Sources" data-testid="pair-sources">
			<h4 class="m-0 text-[12px] font-medium text-muted-foreground">Sources</h4>
			<ol class="m-0 flex list-none flex-col gap-1 p-0">
				{#each turn.sources as source, i (i)}
					<li class="flex min-w-0 flex-col">
						<!-- eslint-disable-next-line svelte/no-navigation-without-resolve -- a cited page on the web, outside Anvil -->
						<a href={source.url} target="_blank" rel="noreferrer" data-link-fetched="true" class="truncate font-sans text-[13px] text-ring underline underline-offset-2">{source.title || source.url}</a>
						<span class="truncate font-mono text-[11px] text-muted-foreground">{source.url}</span>
					</li>
				{/each}
			</ol>
		</section>
	{/if}
	{#if turn.unsourced}
		<span data-testid="pair-unsourced" class="self-start rounded-full border border-[var(--ds-warning)] px-2 text-[length:var(--type-caption)] text-[var(--ds-warning)]">Unsourced</span>
	{/if}
{:else}
	<p class="m-0 max-w-full font-sans text-[14px] leading-[1.5] whitespace-pre-wrap [overflow-wrap:anywhere]">{turn.text}</p>
{/if}
