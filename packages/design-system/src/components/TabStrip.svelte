<script lang="ts">
	// The open pull requests and local reviews as tabs above the screen, with the window tools at the right. Middle-click closes.
	import { chipBtn, stripTools, tab, tabButton, tabClose, tabNew, tabNum, tabSelected, tabStrip, tabTitle } from '../classes.ts';
	import Icon from './Icon.svelte';
	import type { TabData } from '../types.ts';

	let {
		tabs,
		active,
		onSelect,
		onClose,
		onNew,
		onPin,
		onPalette
	}: {
		tabs: TabData[];
		active?: string;
		onSelect?: (id: string) => void;
		onClose?: (id: string) => void;
		onNew?: () => void;
		/** Keeps a preview tab (double-click). */
		onPin?: (id: string) => void;
		onPalette?: () => void;
	} = $props();

	const dotTone: Record<TabData['status'], string> = {
		open: 'bg-[var(--ds-success)]',
		draft: 'bg-[var(--ds-meta)]',
		merged: 'bg-[var(--ds-info)]',
		closed: 'bg-[var(--ds-danger)]',
		checks: 'bg-[var(--ds-warning)]',
		running: 'animate-pulse bg-[var(--ds-brand)]',
		ready: 'bg-[var(--ds-success)] ring-2 ring-[var(--ds-success)]/30',
		attention: 'bg-[var(--ds-warning)]'
	};
</script>

<div class={tabStrip} data-tauri-drag-region>
	<div class="flex min-w-0 overflow-x-auto" role="tablist" aria-label="Open tabs">
		{#each tabs as item (item.id)}
			{@const selected = active === item.id}
			<!-- The tab and its close control are siblings: a button can't hold another button. -->
			<div class="{tab} {selected ? tabSelected : ''}" role="presentation">
				<button
					type="button"
					class={tabButton}
					role="tab"
					aria-selected={selected}
					title={item.number ? `${item.title} · #${item.number}` : item.title}
					onclick={() => onSelect?.(item.id)}
					ondblclick={() => item.preview && onPin?.(item.id)}
					onauxclick={(event) => {
						if (event.button === 1) onClose?.(item.id);
					}}
				>
					<i class="block size-[7px] flex-none rounded-full {dotTone[item.status]}" title={item.status}></i>
					<span class="{tabTitle} {item.preview ? 'italic' : ''}">{item.title}</span>
					{#if item.number}<span class="{tabNum} text-[12px]">#{item.number}</span>{/if}
				</button>
				<button type="button" class={tabClose} aria-label="Close {item.number ? `#${item.number}` : item.title}" onclick={() => onClose?.(item.id)}>
					<Icon name="close" size={10} />
				</button>
			</div>
		{/each}
	</div>
	<button type="button" class={tabNew} title={onPalette ? 'Open a pull request — ⌘K' : 'Open a pull request'} aria-label="Open a pull request" onclick={onNew}>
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
