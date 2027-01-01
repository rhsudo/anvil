<!-- A web page opened in Search, as text, or why it couldn't be. Both layouts draw it; `phone` makes its controls a finger's size. -->
<script lang="ts">
	import { Banner, CopyButton, Spinner } from '@anvil/design-system';
	import { fences } from './diagrams/fences.ts';
	import type { PageAnswerState } from './searchState.svelte.ts';

	let { url, answer, phone = false }: { url: string; answer: PageAnswerState; phone?: boolean } = $props();
</script>

{#snippet original(href: string, text: string)}
	<!-- eslint-disable-next-line svelte/no-navigation-without-resolve -- a page on the web, outside Anvil -->
	<a class="font-mono text-[12px] break-all text-muted-foreground underline underline-offset-2 hover:text-foreground {phone ? 'flex min-h-11 items-center' : ''}" {href} target="_blank" rel="noreferrer">{text}</a>
{/snippet}

{#if answer.kind === 'loading'}
	<p class="m-0 flex items-center gap-2 text-[length:var(--type-caption)] text-muted-foreground" role="status">
		<Spinner label="Opening" />
		Opening the page…
	</p>
{:else if answer.kind === 'failed'}
	<Banner tone="danger" icon="alert">Couldn’t open this page: {answer.message}</Banner>
	{@render original(url, url)}
{:else}
	{@const page = answer.page}
	<article class="flex min-w-0 flex-col gap-2" data-testid="fetched-page">
		<header class="flex items-start gap-2">
			<div class="min-w-0 flex-1">
				<h2 class="m-0 font-sans text-[16px] font-semibold [overflow-wrap:anywhere]">{page.title || page.url}</h2>
				{@render original(page.url, page.url)}
			</div>
			<CopyButton class={phone ? 'min-h-11 min-w-11 flex-none' : 'flex-none'} label="Copy as Markdown" text={() => page.markdown} />
		</header>
		{#if page.thin}
			<Banner tone="warn" icon="alert">This page has almost no text. It may need its own scripts to fill in.</Banner>
			{@render original(page.url, 'Open the original')}
		{:else if !page.html}
			<p class="m-0 text-[length:var(--type-caption)] text-muted-foreground">This page has no text.</p>
		{/if}
		<!-- eslint-disable-next-line svelte/no-at-html-tags -- sanitized on the server (crates/core/src/markdown.rs) -->
		<div {@attach fences} class="anvil-markdown max-w-[var(--measure-prose)] min-w-0 font-sans">{@html page.html}</div>
	</article>
{/if}
