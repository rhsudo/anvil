<script lang="ts">
	// One 36px line for a pull request: state, title, meta, then its actions.
	import { prHead, prMeta, prTitle } from '../classes.ts';
	import Badge from './Badge.svelte';
	import type { PrHeadData } from '../types.ts';
	import type { Snippet } from 'svelte';

	let {
		pr,
		url,
		meta: more,
		actions
	}: {
		pr: PrHeadData;
		/** The PR on Forgejo: an "Open in Forgejo ↗" link before the actions (none for a Local PR's local: url). */
		url?: string;
		/** After the meta words: the update time, say. */
		meta?: Snippet;
		actions?: Snippet;
	} = $props();

	const meta = $derived(
		[
			`${pr.repo} #${pr.number}`,
			`by ${pr.author}`,
			`+${pr.add} −${pr.del}`,
			pr.files === undefined ? '' : `${pr.files} files`
		].filter(Boolean)
	);
</script>

<div class={prHead}>
	<span class="flex-none" data-testid="pr-state"><Badge tone={pr.draft ? 'draft' : pr.state}>{pr.draft ? 'draft' : pr.state}</Badge></span>
	<h1 class={prTitle} title={pr.title}>{pr.title}</h1>
	<span class={prMeta}>
		{#each meta as bit, index (bit)}
			<span class="whitespace-nowrap {index > 2 ? 'hidden min-[1180px]:inline' : ''}">{bit}</span>
		{/each}
		{#if more}{@render more()}{/if}
	</span>
	<span class="flex-1"></span>
	{#if url?.startsWith('http')}<a href={url} target="_blank" rel="noreferrer" class="{prMeta} hover:text-foreground hover:underline">Open in Forgejo ↗</a>{/if}
	{#if actions}{@render actions()}{/if}
</div>
