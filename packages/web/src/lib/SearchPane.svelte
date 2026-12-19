<script lang="ts">
	import { ConnectError } from '@connectrpc/connect';
	import { EmptyState } from '@anvil/design-system';
	import { search } from './api.ts';
	import ConversationView from './ConversationView.svelte';
	import SearchAnswer from './SearchAnswer.svelte';
	import { searchHistoryFor, searchTurnsFor, type SearchTurn } from './searchState.svelte.ts';

	let { paneKey = 'search' }: { paneKey?: string } = $props();

	let loading = $state(false);
	const turns = $derived(searchTurnsFor(paneKey));

	async function ask(raw: string) {
		const query = raw.trim();
		if (!query || loading) return;
		loading = true;
		const history = searchHistoryFor(paneKey);
		const at = history.length;
		history.push({ query, answer: { kind: 'loading' } });
		try {
			const response = await search.search({ query });
			history[at].answer = { kind: 'done', response };
		} catch (e) {
			const error = ConnectError.from(e);
			history[at].answer = { kind: 'error', message: error.rawMessage || error.message };
		} finally {
			loading = false;
		}
	}
</script>

<section class="flex min-h-0 flex-1 flex-col p-3" data-testid="search-pane" aria-label="Search">
	<ConversationView
		{turns}
		{loading}
		label="Search history"
		inputLabel="Search the web"
		placeholder="Ask a question"
		submitLabel="Search"
		onsubmit={ask}
	>
		{#snippet render(turn: SearchTurn)}
			<div class="flex flex-col gap-2">
				<p
					class="m-0 max-w-[85%] self-end rounded-xl bg-muted px-3 py-2.5 font-sans text-[14px] whitespace-pre-wrap [overflow-wrap:anywhere]"
				>
					{turn.query}
				</p>
				<SearchAnswer query={turn.query} answer={turn.answer} />
			</div>
		{/snippet}
		{#snippet empty()}
			<EmptyState title="Search the web" text="Ask a question to get links from the search engines." />
		{/snippet}
	</ConversationView>
</section>
