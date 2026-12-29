<script lang="ts">
	// Over a chart's plot: a tap chooses the point nearest to it, and the arrow keys go from one to the next. It reads as a
	// slider whose value is the chosen point's numbers in words.
	import { focusRing } from '../classes.ts';

	let {
		label,
		count,
		chosen,
		words,
		at,
		onchoose
	}: {
		label: string;
		/** How many points there are. */
		count: number;
		chosen?: number;
		/** The chosen point's numbers. */
		words?: string;
		/** The point at a place in the plot, each 0–1. */
		at: (x: number, y: number) => number | undefined;
		onchoose: (index: number) => void;
	} = $props();

	function tap(e: MouseEvent & { currentTarget: HTMLElement }) {
		const r = e.currentTarget.getBoundingClientRect();
		const i = at((e.clientX - r.left) / r.width, (e.clientY - r.top) / r.height);
		if (i !== undefined) onchoose(i);
	}
	function key(e: KeyboardEvent) {
		const last = count - 1;
		// With none chosen, the newest: the last.
		const to = { ArrowLeft: (chosen ?? count) - 1, ArrowDown: (chosen ?? count) - 1, ArrowRight: (chosen ?? last - 1) + 1, ArrowUp: (chosen ?? last - 1) + 1, Home: 0, End: last }[e.key];
		if (to === undefined) return;
		e.preventDefault();
		onchoose(Math.min(last, Math.max(0, to)));
	}
</script>

{#if count}
	<div
		role="slider"
		tabindex="0"
		class="absolute inset-0 touch-manipulation [-webkit-tap-highlight-color:transparent] {focusRing}"
		aria-label={label}
		aria-valuemin={0}
		aria-valuemax={count - 1}
		aria-valuenow={chosen ?? 0}
		aria-valuetext={words ?? 'Nothing chosen'}
		onclick={tap}
		onkeydown={key}
	></div>
{/if}
