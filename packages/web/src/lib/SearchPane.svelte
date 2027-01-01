<script lang="ts">
	import { EmptyState } from '@anvil/design-system';
	import ConversationView from './ConversationView.svelte';
	import FetchedPage from './FetchedPage.svelte';
	import SearchAnswer from './SearchAnswer.svelte';
	import { Searches, type SearchTurn } from './searchState.svelte.ts';

	let { paneKey = 'search' }: { paneKey?: string } = $props();

	// A pane keeps its key for as long as it is drawn.
	// svelte-ignore state_referenced_locally
	const searches = new Searches(paneKey);
</script>

<section class="flex min-h-0 flex-1 flex-col p-3" data-testid="search-pane" aria-label="Search">
	<ConversationView
		turns={searches.turns}
		loading={searches.loading}
		bind:draft={searches.draft}
		label="Search history"
		inputLabel="Search the web"
		placeholder="Ask a question or paste a link"
		submitLabel="Search"
		onsubmit={searches.ask}
	>
		{#snippet render(turn: SearchTurn)}
			<div class="flex flex-col gap-2">
				<p
					class="m-0 max-w-[85%] self-end rounded-xl bg-muted px-3 py-2.5 font-sans text-[14px] whitespace-pre-wrap [overflow-wrap:anywhere]"
				>
					{turn.query}
				</p>
				{#if turn.kind === 'page'}
					<FetchedPage url={turn.query} answer={turn.answer} />
				{:else}
					<SearchAnswer query={turn.query} answer={turn.answer} busy={searches.loading} onread={searches.ask} />
				{/if}
			</div>
		{/snippet}
		{#snippet empty()}
			<EmptyState title="Search the web" text="Ask a question to get links from the search engines, or paste a link to read that page here." />
		{/snippet}
	</ConversationView>
</section>
