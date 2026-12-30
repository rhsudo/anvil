<script lang="ts">
	// Pages side by side, each as wide as the screen and scrolling by itself. A swipe settles on the next one, by the
	// browser's own scroll snapping; the names above go to any, so a swipe is never the only way. Give it a fixed height.
	import { untrack, type Snippet } from 'svelte';
	import type { PhonePageData } from '../types.ts';
	import { pager, pagerNames, pagerPage, section, sectionCount } from './classes.ts';
	import { pageAt } from './pager.ts';

	let {
		pages,
		current = $bindable(''),
		label,
		tops = {},
		onscrolled,
		children
	}: {
		pages: PhonePageData[];
		/** The page that shows, by its id: the first when it names none. */
		current?: string;
		/** What the pages are, for a screen reader. */
		label: string;
		/** How far down each page opens, by id. */
		tops?: Record<string, number>;
		/** A page was scrolled this far down. */
		onscrolled?: (id: string, top: number) => void;
		children: Snippet<[PhonePageData]>;
	} = $props();

	let names = $state<HTMLElement>();
	let box = $state<HTMLElement>();
	const at = $derived(Math.max(0, pages.findIndex((page) => page.id === current)));

	/** The width the pages were last laid out at: until they settle on a new one, how far the box is scrolled says nothing. */
	let width = 0;
	const settle = () => {
		if (!box) return;
		width = box.clientWidth;
		if (pageAt(box.scrollLeft, width, pages.length) !== at) box.scrollLeft = at * width;
	};
	$effect(settle);
	$effect(() => {
		if (!box) return;
		const resized = new ResizeObserver(settle);
		resized.observe(box);
		return () => resized.disconnect();
	});
	// Only the bar of names scrolls: scrollIntoView would move the page too.
	$effect(() => {
		const name = names?.children[at] as HTMLElement | undefined;
		if (names && name) names.scrollLeft = name.offsetLeft + name.offsetWidth / 2 - names.clientWidth / 2;
	});

	function swiped() {
		if (!box?.clientWidth || box.clientWidth !== width) return;
		const id = pages[pageAt(box.scrollLeft, width, pages.length)]?.id;
		if (id !== undefined && id !== pages[at]?.id) current = id;
	}
	/** Where each page opens: read once, so that scrolling it doesn't move it. */
	const opened = untrack(() => ({ ...tops }));
	// One function for every page: made per page, it would run again, and scroll the page back, each time `pages` changes.
	const opens = (page: HTMLElement) => {
		page.scrollTop = opened[page.dataset.page!] ?? 0;
	};
</script>

<div class="flex h-full min-h-0 flex-col">
	<nav bind:this={names} class={pagerNames} aria-label={label}>
		{#each pages as page, i (page.id)}
			<button type="button" class={section} aria-current={i === at ? 'page' : undefined} onclick={() => (current = page.id)}>
				{page.label}
				{#if page.count !== undefined}<small class={sectionCount}>{page.count}</small>{/if}
			</button>
		{/each}
	</nav>
	<div bind:this={box} class={pager} data-pager onscroll={swiped}>
		{#each pages as page (page.id)}
			<section class={pagerPage} aria-label={page.label} data-page={page.id} {@attach opens} onscroll={(event) => onscrolled?.(page.id, event.currentTarget.scrollTop)}>
				{@render children(page)}
			</section>
		{/each}
	</div>
</div>
