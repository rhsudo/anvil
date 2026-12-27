<script lang="ts">
	// The phone's tabs, at the bottom of the screen. A tab's count says how many things wait there.
	import Icon from '../components/Icon.svelte';
	import type { PhoneTabData } from '../types.ts';
	import { tab, tabCount, tabs as tabsClass } from './classes.ts';

	let { tabs, current }: { tabs: PhoneTabData[]; current?: string } = $props();
</script>

<nav class={tabsClass} aria-label="Main">
	{#each tabs as entry (entry.id)}
		<a class={tab} href={entry.href} aria-current={entry.id === current ? 'page' : undefined}>
			<Icon name={entry.icon} size={22} />
			{entry.label}
			{#if entry.count}
				<span class={tabCount} aria-hidden="true">{entry.count > 99 ? '99+' : entry.count}</span>
				<span class="sr-only">{entry.count} waiting</span>
			{/if}
		</a>
	{/each}
</nav>
