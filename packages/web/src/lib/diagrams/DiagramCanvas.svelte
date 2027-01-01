<script lang="ts">
	// A pan-and-zoom canvas for a rendered diagram (ported from the donor's components/DiagramCanvas.tsx). Inline
	// (`preview`) the whole diagram fits a box at most PREVIEW_MAX_HEIGHT tall (⤢ opens it large); a vertical wheel
	// scrolls the page. `expanded` fills its container and a plain wheel pans. Drag pans, ⌘/Ctrl-wheel zooms at the
	// pointer, and the focused canvas takes arrows, + / − and 0. Panning moves the art with a transform only.
	import { phoneWindow } from '#lib/phone.svelte.ts';
	import { btn } from '@anvil/design-system';
	import { framePage } from './frame.ts';
	import {
		MAX_SCALE,
		ZOOM_STEP,
		clampView,
		expandedView,
		fitView,
		keyAction,
		minScale,
		panBy,
		previewLayout,
		svgSize,
		wheelZoomFactor,
		zoomAt,
		type View
	} from './diagram-view.ts';

	let { svg, source, mode, onExpand }: { svg: string; source: string; mode: 'preview' | 'expanded'; onExpand?: () => void } = $props();

	const hintId = $props.id();
	const art = $derived(svgSize(svg));
	// Mermaid's own max-width would keep the drawing small as its frame is zoomed.
	// Inert: nothing a label holds (a button, a popover) takes the focus or a key. The canvas around the frame has both.
	const page = $derived(
		framePage(`<style>body{margin:0;overflow:hidden}body>svg{display:block;width:100vw;height:100vh;max-width:none!important}</style><body inert>${svg}`)
	);
	let width = $state(0);
	let fillHeight = $state(0);
	// Undefined until the reader pans or zooms: until then the view follows the box size.
	let moved = $state<View>();
	let dragging = $state(false);
	let copied = $state(false);
	let drag: { id: number; x: number; y: number; view: View } | undefined;

	const preview = $derived(mode === 'preview' ? previewLayout(art, width) : undefined);
	const box = $derived({ width, height: preview ? preview.height : fillHeight });
	const initial = $derived(preview ? preview.view : expandedView(art, box));
	const view = $derived(moved ? clampView(moved, art, box) : initial);
	const low = $derived(minScale(art, box));

	function measure(el: HTMLElement) {
		const read = () => {
			width = el.clientWidth;
			if (mode === 'expanded') fillHeight = el.clientHeight;
		};
		read();
		const observer = new ResizeObserver(read);
		observer.observe(el);
		return () => observer.disconnect();
	}

	// Wheel zoom must cancel the page's own zoom and scroll, so it needs a non-passive listener.
	function wheel(el: HTMLElement) {
		const onWheel = (event: WheelEvent) => {
			if (event.ctrlKey || event.metaKey) {
				event.preventDefault();
				const rect = el.getBoundingClientRect();
				const point = { x: event.clientX - rect.left, y: event.clientY - rect.top };
				moved = zoomAt(view, view.scale * wheelZoomFactor(event.deltaY, event.deltaMode), point, art, box);
			} else if (mode === 'expanded') {
				event.preventDefault();
				moved = panBy(view, -event.deltaX, -event.deltaY, art, box);
			} else if (Math.abs(event.deltaX) > Math.abs(event.deltaY)) {
				const next = panBy(view, -event.deltaX, 0, art, box);
				if (next.x !== view.x) {
					event.preventDefault();
					moved = next;
				}
			}
		};
		el.addEventListener('wheel', onWheel, { passive: false });
		return () => el.removeEventListener('wheel', onWheel);
	}

	const zoom = (factor: number) => (moved = zoomAt(view, view.scale * factor, { x: box.width / 2, y: box.height / 2 }, art, box));

	function onKey(event: KeyboardEvent) {
		if (event.metaKey || event.ctrlKey || event.altKey || event.isComposing) return;
		const action = keyAction(event.key, event.shiftKey);
		if (!action) return;
		if ('pan' in action) {
			const next = panBy(view, action.pan.dx, action.pan.dy, art, box);
			// ←/→ stay with the focused canvas even at an edge; ↑/↓ at an edge go back to the page.
			if (next.x === view.x && next.y === view.y) {
				if (action.pan.dx) event.preventDefault();
				return;
			}
			moved = next;
		} else if ('zoom' in action) zoom(action.zoom);
		else moved = undefined;
		event.preventDefault();
	}

	function stop(id = drag?.id, el?: HTMLElement) {
		if (id === undefined || drag?.id !== id) return;
		drag = undefined;
		if (el?.hasPointerCapture(id)) el.releasePointerCapture(id);
		dragging = false;
	}

	async function copy() {
		try {
			await navigator.clipboard.writeText(source);
			copied = true;
			setTimeout(() => (copied = false), 2000);
		} catch {
			copied = false;
		}
	}

	const button = $derived(`${btn('ghost')} border bg-card px-2 py-0.5 disabled:opacity-40 ${phoneWindow() ? 'min-h-11 min-w-11' : ''}`);
</script>

<div class="flex w-full flex-col overflow-hidden rounded-md border bg-card {mode === 'expanded' ? 'h-full' : ''}" data-mode={mode} data-scale={view.scale.toFixed(3)}>
	<!-- Its own row, so the controls never sit over the art. -->
	<div class="flex flex-wrap justify-end gap-1 border-b px-2 py-1.5">
		<button type="button" class={button} aria-label="Zoom out" title="Zoom out (−)" disabled={view.scale <= low + 1e-6} onclick={() => zoom(1 / ZOOM_STEP)}>−</button>
		<button type="button" class={button} aria-label="Zoom in" title="Zoom in (+)" disabled={view.scale >= MAX_SCALE - 1e-6} onclick={() => zoom(ZOOM_STEP)}>+</button>
		<button type="button" class={button} aria-label="Fit diagram" title="Fit the whole diagram" onclick={() => (moved = fitView(art, box))}>Fit</button>
		<button type="button" class={button} aria-label="Reset view" title="Reset view (0)" disabled={!moved} onclick={() => (moved = undefined)}>Reset</button>
		{#if onExpand}
			<button type="button" class={button} aria-label="Expand diagram" title="Expand diagram" aria-haspopup="dialog" onclick={onExpand}>⤢</button>
		{/if}
		<button type="button" class={button} aria-label={copied ? 'Copied diagram source' : 'Copy diagram source'} onclick={copy}>{copied ? 'Copied' : 'Copy'}</button>
	</div>
<div {@attach measure} class="relative shrink-0 overflow-hidden {mode === 'expanded' ? 'min-h-0 flex-1' : ''}" style:height={preview ? `${preview.height}px` : undefined}>
	<!-- The canvas pans and zooms from the keyboard once focused, as the donor's does. -->
	<!-- svelte-ignore a11y_no_noninteractive_tabindex, a11y_no_noninteractive_element_interactions -->
	<div
		{@attach wheel}
		class="absolute inset-0 touch-none outline-none focus-visible:ring-2 focus-visible:ring-ring {dragging ? 'cursor-grabbing' : 'cursor-grab'}"
		role="group"
		aria-roledescription="diagram canvas"
		aria-label="Diagram"
		aria-describedby={hintId}
		tabindex="0"
		onkeydown={onKey}
		onpointerdown={(event) => {
			if (event.button !== 0 || !event.isPrimary) return;
			drag = { id: event.pointerId, x: event.clientX, y: event.clientY, view };
			event.currentTarget.setPointerCapture(event.pointerId);
			event.currentTarget.focus({ preventScroll: true });
			dragging = true;
			event.preventDefault();
		}}
		onpointermove={(event) => {
			if (!drag || drag.id !== event.pointerId) return;
			// In the canvas's own px: the phone's text size (CSS zoom) makes the window's differ.
			const by = event.currentTarget.offsetWidth / event.currentTarget.getBoundingClientRect().width;
			moved = panBy(drag.view, (event.clientX - drag.x) * by, (event.clientY - drag.y) * by, art, box);
		}}
		onpointerup={(event) => stop(event.pointerId, event.currentTarget)}
		onpointercancel={(event) => stop(event.pointerId, event.currentTarget)}
		onlostpointercapture={(event) => stop(event.pointerId, event.currentTarget)}
	>
		<div
			class="origin-top-left"
			style:width="{art.width * view.scale}px"
			style:height="{art.height * view.scale}px"
			style:transform="translate({view.x}px, {view.y}px)"
		>
			<!-- `scheme-light` matches the frame's document: where the two differ, the browser paints an opaque box behind it. -->
			<iframe class="pointer-events-none block size-full border-0 scheme-light" title="Diagram drawing" sandbox="" tabindex="-1" srcdoc={page}></iframe>
		</div>
	</div>
	<span id={hintId} class={mode === 'expanded' ? 'absolute bottom-2 left-2 text-[length:var(--type-caption)] text-muted-foreground' : 'sr-only'}>
		{mode === 'expanded'
			? 'Drag, scroll or use the arrow keys to pan · ⌘-scroll or + / − to zoom · 0 resets'
			: 'Drag or use the arrow keys to pan. Plus and minus zoom, 0 resets.'}
	</span>
</div>
</div>
