<script lang="ts">
	// A page's sections, under its top bar. They scroll sideways when they don't fit; the current one is kept in view.
	import type { PhoneSectionData } from '../types.ts';
	import { section, sectionCount, sectionDot, sections as sectionsClass } from './classes.ts';

	let { sections, current, label = 'Sections' }: { sections: PhoneSectionData[]; current?: string; label?: string } = $props();

	let nav = $state<HTMLElement>();
	// Sections can come after `current`. A count that changes must not move a bar the reader has scrolled, so this is only
	// whether the current one is there.
	const shown = $derived(sections.some((entry) => entry.id === current));
	$effect(() => {
		const on = shown && current && nav?.querySelector('[aria-current]')?.getBoundingClientRect();
		if (!nav || !on) return;
		// Only the bar scrolls: scrollIntoView would move the page too.
		const box = nav.getBoundingClientRect();
		// A page drawn larger or smaller (CSS zoom) scrolls in its own px, not the window's.
		nav.scrollLeft += (on.left + on.width / 2 - (box.left + box.width / 2)) * (nav.offsetWidth / box.width);
	});
</script>

<nav bind:this={nav} class={sectionsClass} aria-label={label}>
	{#each sections as entry (entry.id)}
		<a class={section} href={entry.href} aria-current={entry.id === current ? 'page' : undefined}>
			{entry.label}
			{#if entry.count != null && entry.count !== ''}<small class={sectionCount}>{entry.count}</small>{/if}
			{#if entry.dot}<span role="img" aria-label={entry.dot === 'running' ? 'Running' : 'Ready'} class={sectionDot(entry.dot === 'running')}></span>{/if}
		</a>
	{/each}
</nav>
