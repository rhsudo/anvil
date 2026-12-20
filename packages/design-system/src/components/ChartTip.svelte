<script lang="ts">
	// A chart's hover box, drawn (the app's WebKit shows no native title tooltips): above the point at `x`, `y` in its
	// figure's pixels, shifted sideways to stay inside the figure's `width`.
	let { text, x, y, width }: { text: string; x: number; y: number; width: number } = $props();

	let w = $state(0);
	const left = $derived(Math.max(0, Math.min(x - w / 2, width - w)));
</script>

<div
	class="pointer-events-none absolute z-10 -translate-y-full rounded-[var(--ds-radius)] border border-border bg-popover px-2 py-1 font-sans text-[12px] whitespace-nowrap text-foreground tabular-nums"
	style="left: {left}px; top: {y - 4}px"
	role="tooltip"
	data-testid="chart-tip"
	bind:offsetWidth={w}
>
	{text}
</div>
