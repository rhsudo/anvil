<!-- The burnup at the phone's width. A finger is wider than a day, so a tap or a slide along it picks the nearest one, whose
     numbers show under it. Up and down still scrolls the page. -->
<script lang="ts">
	import { PAD, burnup, nearestDay, utcDay } from './burnup.ts';
	import type { LanePage } from './state.svelte.ts';

	let { view }: { view: LanePage } = $props();

	const H = 200;
	let width = $state(0);
	const chart = $derived(width ? burnup(view.got?.progress, Date.now(), width, H) : undefined);
	const at = $derived(chart?.slots.findIndex((s) => s.d.dayMs === view.shownMs) ?? -1);
	const says = $derived(view.shownDay && `${utcDay(view.shownDay.dayMs)}: scope ${view.shownDay.scope}, done ${view.shownDay.done}`);

	function pick(event: PointerEvent & { currentTarget: SVGSVGElement }) {
		const box = event.currentTarget.getBoundingClientRect();
		// In the chart's own px: the phone's text size (CSS zoom) makes the window's differ.
		const day = nearestDay(chart?.slots ?? [], ((event.clientX - box.left) * width) / box.width);
		if (day) view.shownMs = day.d.dayMs;
	}
	function step(event: KeyboardEvent) {
		const by = { ArrowLeft: -1, ArrowRight: 1 }[event.key];
		const day = by && chart?.slots[at < 0 ? chart.slots.length - 1 : at + by];
		if (!day) return;
		event.preventDefault();
		view.shownMs = day.d.dayMs;
	}
</script>

{#if view.got?.progress?.burnup.length}
	<figure class="grid gap-2" bind:clientWidth={width}>
		{#if chart}
			<svg
				{width}
				height={H}
				class="block touch-pan-y rounded-[var(--ds-phone-radius)] bg-muted/40 select-none"
				role="slider"
				tabindex="0"
				aria-label="Burnup"
				aria-valuemin={0}
				aria-valuemax={chart.slots.length - 1}
				aria-valuenow={at < 0 ? chart.slots.length - 1 : at}
				aria-valuetext={says ?? 'No day picked'}
				onpointerdown={pick}
				onpointermove={pick}
				onkeydown={step}
			>
				<line x1={chart.today} x2={chart.today} y1={PAD} y2={H - PAD} class="stroke-[var(--ds-meta)]" stroke-width="1" />
				{#if chart.slots[at]}<line x1={chart.slots[at].x} x2={chart.slots[at].x} y1={PAD} y2={H - PAD} class="stroke-foreground" stroke-width="1" />{/if}
				<polyline points={chart.scope} fill="none" class="stroke-muted-foreground" stroke-width="2" />
				<polyline points={chart.done} fill="none" class="stroke-[var(--ds-success)]" stroke-width="2" />
				{#if chart.projection}
					{@const j = chart.projection}
					<line x1={j.x1} y1={j.y1} x2={j.x2} y2={j.y2} class="stroke-[var(--ds-success)]" stroke-width="1.5" stroke-dasharray="5 4" />
				{/if}
			</svg>
		{/if}
		<figcaption class="grid gap-1 text-[13px] text-muted-foreground">
			<span class={says ? 'font-[550] text-foreground' : ''} data-testid="burnup-value">{says ?? 'Tap a day for its numbers.'}</span>
			<span class="flex gap-4 font-mono text-[12px]"><span>— scope</span><span class="text-[var(--ds-success)]">— done</span><span>┆ today</span></span>
		</figcaption>
	</figure>
{/if}
