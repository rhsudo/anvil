<script lang="ts">
	// The persistent target for every destination: 240px, darker than the page with no border, or a 48px icon rail.
	// It starts under the title bar; the brand lives in the bar's corner (AppShell). Its foot holds the collapse toggle.
	import { nav, navBadge, navBadgeHot, navCaption, navItem, sideFoot, sidebar } from '../classes.ts';
	import Icon from './Icon.svelte';
	import type { NavGroupData, NavItemData } from '../types.ts';
	import type { Snippet } from 'svelte';

	let {
		groups,
		pinned = [],
		current,
		collapsed = false,
		onNavigate,
		onToggle,
		children
	}: {
		groups: NavGroupData[];
		/** Destinations held at the bottom of the sidebar (Settings), apart from the scrolling groups. */
		pinned?: NavItemData[];
		/** The active destination's id. */
		current?: string;
		collapsed?: boolean;
		onNavigate?: (id: string) => void;
		/** Collapse or expand the sidebar (⌘B); without it, no toggle shows. */
		onToggle?: () => void;
		/** Extra content above the pinned items. */
		children?: Snippet;
	} = $props();

	const width = $derived(collapsed ? 'var(--ds-rail-w)' : 'var(--ds-sidebar-w)');

	function itemClass() {
		return `${navItem} ${collapsed ? 'justify-center px-0' : ''}`;
	}
</script>

<nav class={sidebar} style:width aria-label="Anvil">
	<div class={nav}>
		{#each groups as group, i (i)}
			<!-- A group without a caption leads, as itsaplan's does. Beside the rail a rule stands in for the caption between groups. -->
			{#if !collapsed}{#if group.caption}<p class={navCaption}>{group.caption}</p>{/if}{:else if i > 0}<div class="mx-2 my-1.5 border-t border-border" role="separator"></div>{/if}
			{#each group.items as item (item.id)}{@render navButton(item)}{/each}
		{/each}
	</div>
	{#if children}{@render children()}{/if}
	{#if pinned.length || onToggle}
		<div class="{sideFoot} {collapsed ? 'px-1.5' : ''}">
			{#each pinned as item (item.id)}{@render navButton(item)}{/each}
			{#if onToggle}
				<button type="button" class={itemClass()} title="{collapsed ? 'Expand' : 'Collapse'} sidebar — ⌘B" aria-pressed={collapsed} onclick={onToggle}>
					<Icon name="panel" size={15} class="opacity-85" />
					{#if !collapsed}<span>Collapse</span>{/if}
				</button>
			{/if}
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
