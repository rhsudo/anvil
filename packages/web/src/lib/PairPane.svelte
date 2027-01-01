<!--
	Pair's pane: the repository's pi chat as it runs (thinking, tool calls, the answer rendered), the model it runs
	and Clear to start afresh. Questions go through PairService (its budget, sources and token); the chat is read with
	the shared ChatView. The last answer's fetched sources, or its Unsourced flag, show below the conversation.
-->
<script lang="ts">
	import { Banner, SelectField, btn } from '@anvil/design-system';
	import { pairAvailable } from './mode.svelte.ts';
	import ChatView from './ChatView.svelte';
	import { PairChat } from './pairChat.svelte.ts';

	let { repo }: { repo: string } = $props();

	// Its page makes a new one for another repository.
	// svelte-ignore state_referenced_locally
	const pair = new PairChat(repo);
	const { done, opened } = $derived(pair);
</script>

{#if pairAvailable()}
	<section class="flex min-h-0 flex-1 flex-col gap-2 p-3" data-testid="pair-pane" aria-label="Pair">
		<div class="flex flex-none items-center gap-2">
			<div class="min-w-0 flex-1">
				<SelectField
					ariaLabel="Pair model"
					compact
					bind:value={pair.model}
					options={pair.models}
					disabled={pair.busy || !pair.models.length}
					onchange={(v: string) => void pair.open(v)}
				/>
			</div>
			<button type="button" class={btn()} disabled={pair.busy || pair.state.clearing} onclick={() => void pair.clear()}>Clear</button>
		</div>
		{#each pair.errors as error, i (i)}<Banner tone="danger" icon="alert">{error}</Banner>{/each}
		{#if opened}
			{#key opened.key}
				<ChatView chatId={opened.chatId} onsend={pair.ask} onstop={pair.stop} onrunning={pair.onrunning} answered={done?.id}>
					{#snippet after()}
						{#if done?.sources.length}
							<section class="flex flex-none flex-col gap-1" aria-label="Sources" data-testid="pair-sources">
								<h4 class="m-0 text-[12px] font-medium text-muted-foreground">Sources</h4>
								<!-- A few at a time: the conversation keeps its room in a short console. -->
								<ol class="m-0 flex max-h-24 list-none flex-col gap-1 overflow-y-auto p-0">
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
