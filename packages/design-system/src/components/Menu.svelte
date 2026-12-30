<script lang="ts">
	// A menu anchored to the control that opened it: items, separators, captions, and disabled items with a reason.
	import { menu, menuCaption, menuItem, menuWhy } from '../classes.ts';
	import { press } from '../press.ts';
	import type { MenuItemData } from '../types.ts';

	let {
		open = $bindable(false),
		items,
		anchor,
		align = 'auto',
		matchWidth = false,
		onSelect
	}: {
		open?: boolean;
		items: MenuItemData[];
		/** The element the menu hangs under; the menu is fixed and kept inside the window. */
		anchor?: HTMLElement;
		/** Which edge of the anchor the menu lines up with; auto: the left one in the window's left half. */
		align?: 'auto' | 'start' | 'end';
		/** As wide as the anchor at least (a switcher's list). */
		matchWidth?: boolean;
		onSelect?: (item: MenuItemData) => void;
	} = $props();

	let element = $state<HTMLDivElement>();
	let working = $state(false);
	let position = $state({ top: 0, left: 0, width: 0 });

	$effect(() => {
		if (!open || !anchor || !element) return;
		const rect = anchor.getBoundingClientRect();
		const box = element.getBoundingClientRect();
		// Below the anchor, or above it when there is no room (the status bar); under its left edge in the window's
		// left half, under its right edge otherwise.
		const below = rect.bottom + 2 + box.height + 8 <= window.innerHeight;
		const start = align === 'auto' ? rect.left < window.innerWidth / 2 : align === 'start';
		const left = start ? rect.left : rect.right - box.width;
		position = {
			top: below ? rect.bottom + 2 : Math.max(8, rect.top - box.height - 2),
			left: Math.max(8, Math.min(left, window.innerWidth - box.width - 8)),
			width: matchWidth ? rect.width : 0
		};
	});

	$effect(() => {
		if (!open) return;
		const close = (event: PointerEvent) => {
			if (element && !element.contains(event.target as Node) && !anchor?.contains(event.target as Node)) open = false;
		};
		const escape = (event: KeyboardEvent) => {
			if (event.key === 'Escape') {
				open = false;
				anchor?.focus();
			}
		};
		// role="menu" promises the arrow keys: focus starts on the first item and moves between the enabled ones.
		focusItem(0);
		document.addEventListener('pointerdown', close);
		document.addEventListener('keydown', escape);
		return () => {
			document.removeEventListener('pointerdown', close);
			document.removeEventListener('keydown', escape);
		};
	});

	function enabledItems(): HTMLElement[] {
		return element ? [...element.querySelectorAll<HTMLElement>('[role=menuitem]:not(:disabled)')] : [];
	}

	function focusItem(index: number) {
		queueMicrotask(() => {
			const all = enabledItems();
			all[(index + all.length) % all.length]?.focus();
		});
	}

	function keydown(event: KeyboardEvent) {
		const all = enabledItems();
		const at = all.indexOf(document.activeElement as HTMLElement);
		const next = { ArrowDown: at + 1, ArrowUp: at - 1, Home: 0, End: all.length - 1 }[event.key];
		if (next === undefined) return;
		event.preventDefault();
		focusItem(next);
	}

	/** A choice that starts work keeps the menu open, and spins in it, until the work is done; the other choices are off. */
	async function choose(item: MenuItemData) {
		if (working || item.disabled || item.separator) return;
		const shown = element;
		working = true;
		try {
			const work = item.onselect?.();
			onSelect?.(item);
			if (work instanceof Promise) await work;
		} finally {
			working = false;
		}
		// Closed meanwhile, it may be open again for something else.
		if (element && element !== shown) return;
		open = false;
		anchor?.focus();
	}
</script>

{#if open}
	<div bind:this={element} class={menu} role="menu" tabindex="-1" onkeydown={keydown} style:top="{position.top}px" style:left="{position.left}px" style:min-width={position.width ? `${position.width}px` : undefined}>
		{#each items as item, index (index)}
			{#if item.separator}
				<hr class="my-1 border-0 border-t border-[var(--ds-line)]" />
			{:else if item.caption}
				<div class={menuCaption}>{item.caption}</div>
			{:else if item.href && !item.disabled}
				<a href={item.href} class={menuItem} role="menuitem" title={item.why ?? ''} onclick={() => choose(item)}>
					<span>{item.label}</span>
					{#if item.hint || item.why}<span class={menuWhy}>{item.why ?? item.hint}</span>{/if}
				</a>
			{:else}
				<button type="button" class={menuItem} role="menuitem" disabled={working || item.disabled} title={item.why ?? ''} onclick={press(() => choose(item))}>
					<span>{item.label}</span>
					{#if item.hint || item.why}<span class={menuWhy}>{item.why ?? item.hint}</span>{/if}
				</button>
			{/if}
		{/each}
	</div>
{/if}
