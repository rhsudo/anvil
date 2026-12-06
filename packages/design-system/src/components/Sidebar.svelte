<script lang="ts">
	// The persistent target for every destination: 208px, or a 52px rail. The brand head is the window's drag region in
	// the Tauri app, so the traffic lights and the title move together.
	import { nav, navBadge, navBadgeHot, navCaption, navItem, sideFoot, sidebar, sidebarBrand } from '../classes.ts';
	import Icon from './Icon.svelte';
	import type { NavGroupData, NavItemData } from '../types.ts';
	import type { Snippet } from 'svelte';

	let {
		groups,
		pinned = [],
		current,
		collapsed = false,
		onNavigate,
		children
	}: {
		groups: NavGroupData[];
		/** Destinations held at the bottom of the sidebar (Settings), apart from the scrolling groups. */
		pinned?: NavItemData[];
		/** The active destination's id. */
		current?: string;
		collapsed?: boolean;
		onNavigate?: (id: string) => void;
		/** Extra content above the pinned items. */
		children?: Snippet;
	} = $props();

	const width = $derived(collapsed ? 'var(--ds-rail-w)' : 'var(--ds-sidebar-w)');

	function itemClass() {
		return `${navItem} ${collapsed ? 'justify-center px-0' : ''}`;
	}
</script>

<nav class={sidebar} style:width aria-label="Anvil">
	<!-- The window's drag region: in the app, the overlay title bar draws the traffic lights here. It stays when the
	     rail is collapsed, so the window can always be moved. -->
	<div class="h-[var(--ds-bar-h)] flex-none" data-tauri-drag-region></div>
	<div class={sidebarBrand} class:justify-center={collapsed}>
		<svg viewBox="0 0 64 64" class="size-[18px] flex-none text-[var(--ds-brand)]" aria-hidden="true"
			><path fill="currentColor" d="M5 23C9 17 16 14 25 14H59V27H43V31H37V41C37 45 45 45 47 49V56H17V49C19 45 27 45 27 41V31L12 29C8 28 5 26 5 23Z" /></svg
		>
		{#if !collapsed}<b class="font-sans text-[13px] font-semibold leading-none tracking-[-.01em]">Anvil</b>{/if}
	</div>
	<div class={nav}>
		{#each groups as group (group.caption)}
			{#if !collapsed}<p class={navCaption}>{group.caption}</p>{/if}
			{#each group.items as item (item.id)}{@render navButton(item)}{/each}
		{/each}
	</div>
	{#if children}{@render children()}{/if}
	{#if pinned.length}
		<div class="{sideFoot} {collapsed ? 'px-1.5' : ''}">
			{#each pinned as item (item.id)}{@render navButton(item)}{/each}
		</div>
	{/if}
</nav>

{#snippet navButton(item: NavItemData)}
	{@const active = current === item.id}
	{#if item.href}
		<a
			href={item.href}
			class={itemClass()}
			aria-current={active ? 'page' : undefined}
			title={collapsed ? item.label : (item.title ?? item.label)}
			onclick={() => onNavigate?.(item.id)}
		>
			{@render navInner(item)}
		</a>
	{:else}
		<button
			type="button"
			class={itemClass()}
			aria-current={active ? 'page' : undefined}
			title={collapsed ? item.label : (item.title ?? item.label)}
			onclick={() => onNavigate?.(item.id)}
		>
			{@render navInner(item)}
		</button>
	{/if}
{/snippet}

{#snippet navInner(item: NavItemData)}
	<Icon name={item.icon} size={15} class="opacity-85" />
	{#if !collapsed}
		<span>{item.label}</span>
		{#if item.badge}<span class="{navBadge} {item.hot ? navBadgeHot : ''}">{item.badge}</span>{/if}
	{/if}
{/snippet}
