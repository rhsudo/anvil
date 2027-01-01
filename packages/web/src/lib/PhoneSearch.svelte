<!-- Web search on the phone: links from the search engines, or a pasted link's page as text, no model. The computer's is SearchPane; the searches are the
     same ones. -->
<script lang="ts">
	import { EmptyState, PhoneComposer } from '@anvil/design-system';
	import FetchedPage from './FetchedPage.svelte';
	import SearchAnswer from './SearchAnswer.svelte';
	import { Searches, type SearchTurn } from './searchState.svelte.ts';

	const searches = new Searches();
	let box = $state<HTMLElement>();
	/** A search shows from its top, as it is asked and again once its answer gives it the room, so a long one reads from its start. */
	const toTop = (answer: SearchTurn['answer']['kind']) => (turn: HTMLElement) => {
		if (answer && box) box.scrollTop = turn.offsetTop;
	};
</script>

<section class="flex h-full min-h-0 flex-col" aria-label="Search" data-testid="search-pane">
	<div class="relative min-h-0 flex-1 overflow-y-auto" bind:this={box}>
		<ol aria-label="Search history">
			{#each searches.turns as turn, i (i)}
				<li class="flex flex-col gap-3 px-4 py-3 {turn.kind === 'search' ? '[&_a]:flex [&_a]:min-h-11 [&_a]:items-center [&_a]:[overflow-wrap:anywhere] [&_button]:min-h-11' : ''}" data-testid="turn" {@attach toTop(turn.answer.kind)}>
					<p class="max-w-[85%] self-end rounded-xl bg-muted px-3 py-2.5 font-sans text-[15px] whitespace-pre-wrap [overflow-wrap:anywhere]">{turn.query}</p>
					{#if turn.kind === 'page'}
						<FetchedPage url={turn.query} answer={turn.answer} phone />
					{:else}
						<SearchAnswer query={turn.query} answer={turn.answer} busy={searches.loading} onread={searches.ask} />
					{/if}
				</li>
			{/each}
		</ol>
		{#if !searches.turns.length}<EmptyState title="Search the web" text="Type a few words to get links from the search engines, or paste a link to read that page here." />{/if}
	</div>
	<PhoneComposer
		label="Search the web"
		placeholder="Search, or paste a link"
		bind:value={searches.draft}
		blocked={searches.loading}
		onsend={(query: string) => {
			searches.draft = '';
			void searches.ask(query);
		}}
	/>
</section>
