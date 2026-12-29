<script lang="ts">
	// A phone page's top bar: its title, a line under it, Back on a page opened from a tab, and room for buttons (iconBtn).
	import Icon from '../components/Icon.svelte';
	import type { Snippet } from 'svelte';
	import { bar, barRow, barSub, barText, barTitle, iconBtn } from './classes.ts';

	let {
		title,
		sub,
		back,
		actions
	}: {
		title: string;
		sub?: string;
		/** Where Back leads; without it there is no Back. */
		back?: string;
		actions?: Snippet;
	} = $props();
</script>

<header class={bar}>
	<div class={barRow(!!back)}>
		{#if back}
			<a class={iconBtn} href={back} aria-label="Back"><Icon name="chevron-left" size={22} /></a>
		{/if}
		<div class={barText}>
			<h1 class={barTitle(!!back)}>{title}</h1>
			{#if sub}<p class={barSub}>{sub}</p>{/if}
		</div>
		{@render actions?.()}
	</div>
</header>
