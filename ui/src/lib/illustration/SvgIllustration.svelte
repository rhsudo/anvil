<script lang="ts">
	// A section's picture (ported from the donor's components/SvgIllustration.tsx): the model's SVG frames play inside a
	// sandboxed, opaque-origin iframe (document.ts) that only runs our player. Play, pause, step, scrub, speed, restart,
	// scenario; an explorable picture selects its parts, and Expand shows it large beside its details. Left out: the
	// donor's xyflow explorer canvas (pan and zoom over the drawing); the drawing selects its own parts.
	import type { Evidence, Illustration } from '../../client/anvil/v1/guide_pb.ts';
	import { btn } from '@anvil/design-system';
	import { buildSvgIllustrationDocument } from './document.ts';
	import { diagramFocus } from './exploration.ts';
	import DiagramInspector from './DiagramInspector.svelte';

	let { illustration, onshowcode }: { illustration: Illustration; onshowcode?: (e: Evidence) => void } = $props();

	let scenario = $state(0);
	let index = $state(0);
	let playing = $state(false);
	let speed = $state(1);
	let ready = $state(false);
	let error = $state('');
	let ratio = $state(560 / 300);
	let reload = $state(0);
	let selection = $state<string | null>(null);
	let open = $state(false);
	let frameEl = $state<HTMLIFrameElement>();
	let dialog = $state<HTMLDialogElement>();
	const dark = () => document.documentElement.classList.contains('dark');

	const doc = $derived.by(() => {
		void reload;
		const token = crypto.randomUUID();
		return { token, html: buildSvgIllustrationDocument($state.snapshot(illustration), token, dark() ? 'dark' : 'light') };
	});
	const selected = $derived(illustration.scenarios[scenario]);
	const frame = $derived(selected.frames[index]);
	const last = $derived(selected.frames.length - 1);

	function send(command: string, extra: Record<string, unknown> = {}) {
		frameEl?.contentWindow?.postMessage({ type: 'anvil-illustration-control', token: doc.token, command, ...extra }, '*');
	}

	// The frame announces 'ready' (and is asked again on load); until then the controls wait.
	$effect(() => {
		const { token } = doc;
		void open;
		ready = false;
		playing = false;
		error = '';
		const timeout = setTimeout(() => (error = 'The illustration did not load. Reload it to try again.'), 8000);
		const receive = (event: MessageEvent) => {
			if (event.source !== frameEl?.contentWindow) return;
			const d = event.data as Record<string, unknown> | null;
			if (!d || d.type !== 'anvil-illustration' || d.token !== token) return;
			const ids = [...(illustration.exploration?.entities ?? []), ...(illustration.exploration?.relationships ?? [])].map((e) => e.id);
			if (d.event === 'select' && typeof d.id === 'string' && ids.includes(d.id)) {
				selection = d.id;
				playing = false;
			}
			if (d.event === 'ready') {
				clearTimeout(timeout);
				ready = true;
				if (typeof d.width === 'number' && typeof d.height === 'number' && d.height > 0) ratio = d.width / d.height;
				send('theme', { dark: dark() });
				send('show', { scenario, index, animate: false });
			}
			if (d.event === 'error') {
				clearTimeout(timeout);
				error = typeof d.message === 'string' ? d.message : 'Illustration unavailable.';
				ready = playing = false;
			}
		};
		window.addEventListener('message', receive);
		return () => {
			clearTimeout(timeout);
			window.removeEventListener('message', receive);
		};
	});

	$effect(() => {
		const ids = illustration.exploration ? diagramFocus(illustration.exploration, selection) : [];
		if (ready) send('focus', { ids });
	});

	$effect(() => {
		void doc;
		const observer = new MutationObserver(() => send('theme', { dark: dark() }));
		observer.observe(document.documentElement, { attributes: true, attributeFilter: ['class'] });
		const hidden = () => {
			if (document.hidden) {
				playing = false;
				send('pause');
			}
		};
		document.addEventListener('visibilitychange', hidden);
		return () => {
			observer.disconnect();
			document.removeEventListener('visibilitychange', hidden);
		};
	});

	$effect(() => {
		if (!playing || !ready) return;
		const [s, i, end] = [scenario, index, last];
		const timer = setTimeout(() => {
			if (i >= end) playing = false;
			else {
				index = i + 1;
				send('show', { scenario: s, index: i + 1, animate: true });
			}
		}, 2400 / speed);
		return () => clearTimeout(timer);
	});

	function go(next: number, animate = true) {
		playing = false;
		index = next;
		send('show', { scenario, index: next, animate });
	}
	function select(id: string | null) {
		selection = id;
	}
	function showCode(e: Evidence) {
		playing = false;
		dialog?.close();
		requestAnimationFrame(() => onshowcode?.(e));
	}
	const caption = 'text-[length:var(--type-caption)] text-muted-foreground';
</script>

{#snippet scenarios()}
	<div class="flex flex-wrap items-center gap-2 {caption}">
		{#if illustration.scenarios.length > 1}
			<label
				>Scenario
				<select
					class="ml-1 rounded border border-input bg-background px-1"
					aria-label="Illustration scenario"
					disabled={!ready}
					value={scenario}
					onchange={(e) => {
						scenario = Number(e.currentTarget.value);
						index = 0;
						playing = false;
						send('show', { scenario, index: 0, animate: false });
					}}
				>
					{#each illustration.scenarios as s, i (s.id)}<option value={i}>{s.title}</option>{/each}
				</select>
			</label>
		{/if}
		<p>{selected.input}</p>
	</div>
{/snippet}

{#snippet controls()}
	{#if last > 0}
		<div class="flex items-center gap-1" role="group" aria-label="Illustration playback">
			<button type="button" class={btn('ghost')} aria-label="Previous illustration step" disabled={!ready || index === 0} onclick={() => go(index - 1)}>‹</button>
			<button
				type="button"
				class={btn()}
				disabled={!ready}
				aria-label={playing ? 'Pause illustration' : 'Play illustration'}
				aria-pressed={playing}
				onclick={() => {
					if (index === last) go(0, false);
					send(playing ? 'pause' : 'resume');
					playing = !playing;
				}}>{playing ? 'Pause' : 'Play'}</button
			>
			<button type="button" class={btn('ghost')} aria-label="Next illustration step" disabled={!ready || index === last} onclick={() => go(index + 1)}>›</button>
			<input
				class="min-w-0 flex-1"
				type="range"
				aria-label="Illustration timeline"
				min="0"
				max={last}
				step="1"
				value={index}
				disabled={!ready}
				aria-valuetext="{index + 1} of {last + 1}: {frame.title}"
				oninput={(e) => go(Number(e.currentTarget.value), false)}
			/>
			<label
				><span class="sr-only">Playback speed</span>
				<select class="rounded border border-input bg-background px-1 {caption}" bind:value={speed}>
					<option value={0.5}>0.5×</option>
					<option value={1}>1×</option>
					<option value={2}>2×</option>
				</select>
			</label>
			<button type="button" class={btn('ghost')} aria-label="Restart illustration" disabled={!ready} onclick={() => go(0, false)}>↺</button>
		</div>
	{/if}
{/snippet}

{#snippet drawing()}
	<div class="w-full overflow-hidden rounded-md border border-border/50" style:aspect-ratio={ratio}>
		{#if error}
			<div role="alert" class="flex flex-col gap-2 p-3 text-[13px]">
				<p>Illustration unavailable. You can still read the explanation and code.</p>
				<details><summary class="cursor-pointer">Details</summary><p class={caption}>{error}</p></details>
				<button type="button" class="{btn()} self-start" onclick={() => reload++}>Reload illustration</button>
			</div>
		{:else}
			<iframe
				bind:this={frameEl}
				class="block size-full border-0"
				title={illustration.title}
				sandbox="allow-scripts"
				referrerpolicy="no-referrer"
				srcdoc={doc.html}
				onload={() => send('announce')}
			></iframe>
		{/if}
	</div>
{/snippet}

{#snippet frameCaption()}
	<div class="text-[13px]" aria-live={playing ? 'off' : 'polite'}>
		<div class="flex items-baseline gap-2">
			{#if last > 0}<span class="font-mono {caption}">{index + 1} / {last + 1}</span>{/if}
			<strong>{frame.title}</strong>
		</div>
		<p class="text-muted-foreground">{frame.caption}</p>
		{#if frame.evidence && onshowcode}
			{@const evidence = frame.evidence}
			<button type="button" class="text-[length:var(--type-caption)] underline" onclick={() => showCode(evidence)}>Show supporting code</button>
		{/if}
	</div>
{/snippet}

<figure class="mb-4 flex flex-col gap-2" aria-label={illustration.title} data-testid="illustration">
	<div class="flex items-start justify-between gap-2">
		<p class="text-[13.5px]">{illustration.takeaway}</p>
		<button
			type="button"
			class="{btn('ghost')} shrink-0"
			aria-label={illustration.exploration ? 'Explore diagram' : 'Expand illustration'}
			aria-haspopup="dialog"
			onclick={() => {
				playing = false;
				open = true;
				dialog?.showModal();
			}}>{illustration.exploration ? 'Explore' : '⤢'}</button
		>
	</div>
	{#if !open}
		{@render scenarios()}
		{@render controls()}
		{@render drawing()}
		{#if illustration.exploration}
			<DiagramInspector exploration={illustration.exploration} selected={selection} onselect={select} onshowcode={onshowcode ? showCode : undefined} compact />
		{/if}
		{@render frameCaption()}
	{/if}
	<details class={caption}>
		<summary class="cursor-pointer">About this illustration</summary>
		<p>{illustration.assumptions}</p>
		<p>{illustration.plan?.encodings}</p>
		{#if illustration.plan?.motion}<p>Playback shows event order, not elapsed execution time.</p>{/if}
	</details>
	<dialog
		bind:this={dialog}
		class="m-auto max-h-[92vh] w-[min(1200px,94vw)] max-w-none overflow-y-auto rounded-lg border bg-background p-4 text-foreground backdrop:bg-black/50"
		aria-label={illustration.title}
		onclose={() => {
			open = false;
			playing = false;
		}}
	>
		{#if open}
			<div class="flex flex-col gap-2">
				<div class="flex items-center justify-between gap-2">
					<h2 class="font-semibold">{illustration.title}</h2>
					<button type="button" class={btn('ghost')} onclick={() => dialog?.close()}>Close</button>
				</div>
				<p class="text-[13.5px]">{illustration.takeaway}</p>
				{@render scenarios()}
				{@render controls()}
				{#if illustration.exploration && !error}
					<div class="grid gap-3 md:grid-cols-[minmax(0,1fr)_300px]">
						{@render drawing()}
						<DiagramInspector exploration={illustration.exploration} selected={selection} onselect={select} onshowcode={onshowcode ? showCode : undefined} />
					</div>
				{:else}
					{@render drawing()}
				{/if}
				{@render frameCaption()}
			</div>
		{/if}
	</dialog>
</figure>
