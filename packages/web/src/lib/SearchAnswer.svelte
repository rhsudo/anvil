<script lang="ts">
	import { Banner, btn, EmptyState, Spinner, tag } from '@anvil/design-system';
	import { BenchReason, Engine } from '../client/anvil/v1/search_pb.ts';
	import type { SearchAnswerState } from './searchState.svelte.ts';

	let {
		query,
		answer,
		busy,
		onread
	}: {
		query: string;
		answer: SearchAnswerState;
		/** An answer is on its way: nothing else can be asked. */
		busy: boolean;
		/** Opens a result's page in the pane. */
		onread: (url: string) => void;
	} = $props();

	function engineLabel(engine: Engine | string | number): string {
		switch (engine) {
			case Engine.BING:
				return 'Bing';
			case Engine.RIGHTDAO:
				return 'RightDao';
			case Engine.DUCKDUCKGO:
				return 'DuckDuckGo';
			case Engine.UNSPECIFIED:
				return 'Unknown engine';
			default:
				return String(engine);
		}
	}

	function reasonLabel(reason: BenchReason | string | number): string {
		switch (reason) {
			case BenchReason.CAPTCHA:
				return 'Captcha';
			case BenchReason.REFUSED:
				return 'Refused';
			case BenchReason.RATE_LIMITED:
				return 'Rate limited';
			case BenchReason.UNREACHABLE:
				return 'Unreachable';
			case BenchReason.UNSPECIFIED:
				return 'Unknown reason';
			default:
				return String(reason);
		}
	}

	const response = $derived(answer.kind === 'done' ? answer.response : undefined);
	const answeredText = $derived((response?.answered ?? []).map((engine) => engineLabel(engine)).join(', ') || 'none');
	const benchedText = $derived(
		(response?.benched ?? [])
			.map((benched) => {
				const retry = benched.retrySeconds > 0 ? `, retry ${benched.retrySeconds}s` : '';
				return `${engineLabel(benched.engine)} (${reasonLabel(benched.reason)}${retry})`;
			})
			.join('; ')
	);
</script>

{#if answer.kind === 'loading'}
	<p class="m-0 flex items-center gap-2 text-[length:var(--type-caption)] text-muted-foreground" role="status">
		<Spinner label="Searching" />
		Searching…
	</p>
{:else if answer.kind === 'error'}
	<Banner tone="danger" icon="alert">{answer.message}</Banner>
{:else if response}
	{#if response.results.length}
		<ul class="flex flex-col gap-3" aria-label="Results">
			{#each response.results as result, i (i)}
				<li
					class="flex flex-col gap-1 rounded-[var(--ds-radius)] border border-border bg-card p-3"
					data-testid="search-result"
				>
					<!-- eslint-disable-next-line svelte/no-navigation-without-resolve -- a search result on the web, outside Anvil -->
					<a class="font-sans text-[14px] font-medium text-foreground underline decoration-muted-foreground/40 underline-offset-2 hover:decoration-foreground" href={result.url} target="_blank" rel="noreferrer">{result.title || result.url}</a>
					<span class="font-mono text-[12px] break-all text-muted-foreground">{result.url}</span>
					{#if result.snippet}
						<p class="m-0 font-sans text-[13px] leading-[1.45] text-foreground/85">{result.snippet}</p>
					{/if}
					{#if result.engines.length}
						<div class="flex flex-wrap gap-1">
							{#each result.engines as engine, j (j)}
								<span class={tag}>{engineLabel(engine)}</span>
							{/each}
						</div>
					{/if}
					<button type="button" class="{btn()} mt-1 self-start" disabled={busy} aria-label="Read here: {result.title || result.url}" onclick={() => onread(result.url)}>Read here</button>
				</li>
			{/each}
		</ul>
	{:else if !response.answered.length && response.benched.length}
		<EmptyState title="All engines are benched" text={`No engine answered “${query}”.`} />
	{:else}
		<EmptyState title="No results" text={`No results for “${query}”.`} />
	{/if}
	<p
		data-testid="search-status"
		class="m-0 flex flex-wrap gap-x-3 gap-y-1 text-[length:var(--type-caption)] text-muted-foreground"
	>
		<span>Answered: {answeredText}</span>
		{#if response.benched.length}<span>Benched: {benchedText}</span>{/if}
	</p>
{/if}
