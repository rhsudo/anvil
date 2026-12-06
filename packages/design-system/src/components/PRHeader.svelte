<script lang="ts">
	// One 36px line for a pull request: state, title, meta, then the two actions that matter and a menu.
	import { prHead, prMeta, prTitle } from '../classes.ts';
	import Badge from './Badge.svelte';
	import type { PullRequestData } from '../types.ts';
	import type { Snippet } from 'svelte';

	let {
		pr,
		actions
	}: { pr: PullRequestData; actions?: Snippet } = $props();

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
	<Badge tone={pr.draft ? 'draft' : pr.state}>{pr.draft ? 'draft' : pr.state}</Badge>
	<h1 class={prTitle} title={pr.title}>{pr.title}</h1>
	<span class={prMeta}>
		{#each meta as bit, index (bit)}
			<span class="whitespace-nowrap {index > 2 ? 'hidden min-[1180px]:inline' : ''}">{bit}</span>
		{/each}
	</span>
	<span class="flex-1"></span>
	{#if actions}{@render actions()}{/if}
</div>
