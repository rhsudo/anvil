<script lang="ts">
	// The open tabs above the screen, with the window tools at the right. Middle-click closes a tab; right-click opens its
	// menu: Pin or Unpin, Close, Close others and Close all (which leave the pinned tabs). A pinned tab is compact, on
	// the left, and has no close control.
	import { chipBtn, stripTools, tab, tabButton, tabClose, tabNew, tabNum, tabSelected, tabStrip, tabTitle } from '../classes.ts';
	import Icon from './Icon.svelte';
	import Menu from './Menu.svelte';
	import type { MenuItemData, TabData } from '../types.ts';

	let {
		tabs,
		active,
		onSelect,
		onClose,
		onNew,
		onPin,
		onUnpin,
		onCloseOthers,
		onCloseAll,
		onPalette
	}: {
		tabs: TabData[];
		active?: string;
		onSelect?: (id: string) => void;
		onClose?: (id: string) => void;
		/** The + button: a new tab. */
		onNew?: () => void;
		onPin?: (id: string) => void;
		onUnpin?: (id: string) => void;
		/** Closes every tab but this one and the pinned ones. */
		onCloseOthers?: (id: string) => void;
		/** Closes every tab but the pinned ones. */
		onCloseAll?: () => void;
		onPalette?: () => void;
	} = $props();

	const dotTone: Record<NonNullable<TabData['status']>, string> = {
		open: 'bg-[var(--ds-success)]',
		draft: 'bg-[var(--ds-meta)]',
		merged: 'bg-[var(--ds-info)]',
		closed: 'bg-[var(--ds-danger)]',
		checks: 'bg-[var(--ds-warning)]',
		running: 'animate-pulse bg-[var(--ds-brand)]',
		ready: 'bg-[var(--ds-success)] ring-2 ring-[var(--ds-success)]/30',
		attention: 'bg-[var(--ds-warning)]'
	};

	// The right-clicked tab's menu, anchored to it.
	let menuFor = $state('');
	const anchors: Record<string, HTMLElement> = $state({});
	const menu = $derived.by((): MenuItemData[] => {
		const item = tabs.find((t) => t.id === menuFor);
		if (!item) return [];
		return [
			item.pinned
				? { label: 'Unpin', onselect: () => onUnpin?.(item.id) }
				: { label: 'Pin', hint: 'visits open new tabs', onselect: () => onPin?.(item.id) },
			{ label: 'Close', disabled: item.pinned, why: item.pinned ? 'Unpin it first' : undefined, onselect: () => onClose?.(item.id) },
			{ separator: true },
			{ label: 'Close others', disabled: !tabs.some((t) => t.id !== item.id && !t.pinned), onselect: () => onCloseOthers?.(item.id) },
			{ label: 'Close all', hint: 'pinned tabs stay', disabled: !tabs.some((t) => !t.pinned), onselect: () => onCloseAll?.() }
		];
	});
</script>

<div class={tabStrip} data-tauri-drag-region>
	<div class="flex min-w-0 overflow-x-auto [scrollbar-width:none]" role="tablist" aria-label="Open tabs">
		{#each tabs as item (item.id)}
			{@const selected = active === item.id}
			<!-- The tab and its close control are siblings: a button can't hold another button. -->
			<div class="{tab} {selected ? tabSelected : ''} {item.pinned ? 'max-w-[150px]' : ''}" role="presentation" bind:this={anchors[item.id]}>
				<button
					type="button"
					class={tabButton}
					role="tab"
					aria-selected={selected}
					data-pinned={item.pinned ? '' : undefined}
					title={`${item.number ? `${item.title} · #${item.number}` : item.title}${item.pinned ? ' (pinned)' : ''}`}
					onclick={() => onSelect?.(item.id)}
					oncontextmenu={(event) => {
						event.preventDefault();
						menuFor = item.id;
					}}
					onauxclick={(event) => {
						if (event.button === 1 && !item.pinned) onClose?.(item.id);
					}}
				>
					{#if item.pinned}<Icon name="pin" size={12} />{/if}
					{#if item.status}<i class="block size-[7px] flex-none rounded-full {dotTone[item.status]}" title={item.status}></i>{/if}
					<span class={tabTitle}>{item.title}</span>
					{#if item.number}<span class="{tabNum} text-[12px]">#{item.number}</span>{/if}
				</button>
				{#if !item.pinned}
					<button type="button" class={tabClose} aria-label="Close {item.title}" onclick={() => onClose?.(item.id)}>
						<Icon name="close" size={10} />
					</button>
				{/if}
			</div>
		{/each}
	</div>
	<Menu bind:open={() => menuFor !== '', (o) => (menuFor = o ? menuFor : '')} anchor={anchors[menuFor]} items={menu} />
	<button type="button" class={tabNew} title="New tab" aria-label="New tab" onclick={onNew}>
		<Icon name="plus" size={14} />
	</button>
	<!-- A chip only for what its host wires: an unwired one would look like it works. -->
	{#if onPalette}
		<div class={stripTools}>
			<button type="button" class={chipBtn} title="Command palette — ⌘K" onclick={onPalette}>
				<span>⌘K</span>
			</button>
		</div>
	{/if}
</div>
