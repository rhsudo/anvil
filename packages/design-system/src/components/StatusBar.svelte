<script lang="ts">
	// What is running, and when it last looked: 28px on the sidebar's surface, always visible, nothing else pinned.
	import { beacon, beaconTone, statusBar, statusItem, statusSep } from '../classes.ts';
	import Icon from './Icon.svelte';
	import Menu from './Menu.svelte';
	import type { StatusItemData } from '../types.ts';
	import type { Snippet } from 'svelte';

	let {
		items,
		right,
		children
	}: {
		items: StatusItemData[];
		/** The right-hand lane count and the shortcut key. */
		right?: Snippet;
		/** Anything else that belongs in the bar. */
		children?: Snippet;
	} = $props();

	let openId = $state<string | null>(null);
	let anchor = $state<HTMLElement>();
	const openItem = $derived(items.find((item) => item.id === openId));
</script>

<footer class={statusBar} aria-label="Status">
	{#each items.filter((item) => !item.hidden) as item (item.id)}
		{#if item.separator}<span class={statusSep}></span>{/if}
		{#if item.menu}
			<button
				type="button"
				class="{statusItem} {openId === item.id ? 'bg-muted text-foreground' : ''}"
				data-testid={item.testid}
				title={item.title ?? item.label}
				aria-haspopup="menu"
				aria-expanded={openId === item.id}
				onclick={(event) => {
					anchor = event.currentTarget;
					openId = openId === item.id ? null : item.id;
				}}
			>
				{#if item.beacon}<i class="{beacon} {beaconTone[item.beacon]}"></i>{/if}
				<span>{item.label}</span>
				<Icon name="chevron-down" size={11} class="rotate-180 opacity-70" />
			</button>
		{:else if item.onclick}
			<button type="button" class={statusItem} data-testid={item.testid} title={item.title ?? item.label} onclick={item.onclick}>
				{#if item.beacon}<i class="{beacon} {beaconTone[item.beacon]}"></i>{/if}
				<span>{item.label}</span>
			</button>
		{:else}
			<span class={statusItem} data-testid={item.testid} title={item.title ?? item.label}>
				{#if item.beacon}<i class="{beacon} {beaconTone[item.beacon]}"></i>{/if}
				<span>{item.label}</span>
			</span>
		{/if}
	{/each}
	{#if children}{@render children()}{/if}
	{#if openItem?.menu}
		<Menu
			bind:open={() => openId !== null, (open) => (openId = open ? openId : null)}
			items={openItem.menu}
			{anchor}
		/>
	{/if}
	{#if right}<span class="ml-auto flex items-center gap-2.5">{@render right()}</span>{/if}
</footer>
