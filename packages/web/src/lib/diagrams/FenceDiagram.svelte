<script lang="ts">
	// A ```d2 or ```mermaid fence, drawn (ported from the donor's MermaidDiagram.tsx and the fence use of D2Diagram.tsx).
	// A source that does not compile shows the parser's message and the source, never a blank frame.
	import { phoneWindow } from '#lib/phone.svelte.ts';
	import DiagramCanvas from './DiagramCanvas.svelte';
	import { renderD2, type D2Frame } from './d2.ts';
	import { renderMermaid } from './mermaid.ts';
	import { btn } from '@anvil/design-system';

	let { lang, source }: { lang: 'd2' | 'mermaid'; source: string } = $props();

	let dark = $state(document.documentElement.classList.contains('dark'));
	let frames = $state<D2Frame[]>();
	let error = $state('');
	let step = $state(0);
	let dialog = $state<HTMLDialogElement>();
	let open = $state(false);

	$effect(() => {
		const observer = new MutationObserver(() => (dark = document.documentElement.classList.contains('dark')));
		observer.observe(document.documentElement, { attributes: true, attributeFilter: ['class'] });
		return () => observer.disconnect();
	});

	$effect(() => {
		let cancelled = false;
		const [kind, text, theme] = [lang, source, dark];
		frames = undefined;
		error = '';
		const job = kind === 'd2' ? renderD2(text, theme) : renderMermaid(text, theme).then((svg) => [{ id: 'overview', name: 'Overview', svg }]);
		job.then(
			(f) => {
				if (cancelled) return;
				frames = f;
				step = Math.min(step, f.length - 1);
			},
			(e: unknown) => {
				if (!cancelled) error = e instanceof Error ? e.message : String(e);
			}
		);
		return () => (cancelled = true);
	});

	const frame = $derived(frames?.[step]);
	/** On the phone, what is tapped is 44 px. */
	const tap = $derived(phoneWindow() ? 'min-h-11 min-w-11' : '');
</script>

<figure class="my-2 flex flex-col gap-1" aria-label={lang === 'd2' ? 'D2 diagram' : 'Mermaid diagram'} data-testid="fence-diagram" data-lang={lang}>
	{#if frame}
		<DiagramCanvas svg={frame.svg} {source} mode="preview" onExpand={() => (dialog?.showModal(), (open = true))} />
		{#if frames && frames.length > 1}
			<div class="flex flex-wrap items-center gap-1 text-[length:var(--type-caption)]" role="group" aria-label="Diagram frames">
				<button type="button" class="{btn('ghost')} {tap}" disabled={step === 0} onclick={() => step--}>‹ Previous</button>
				{#each frames as f, i (f.id)}
					<button type="button" class="{btn('ghost')} {tap} {i === step ? 'font-medium text-foreground' : ''}" aria-pressed={i === step} onclick={() => (step = i)}>{f.name}</button>
				{/each}
				<button type="button" class="{btn('ghost')} {tap}" disabled={step === frames.length - 1} onclick={() => step++}>Next ›</button>
			</div>
		{/if}
		<details class="text-[length:var(--type-caption)] text-muted-foreground">
			<summary class="cursor-pointer {tap && 'min-h-11 content-center'}">Diagram source</summary>
			<pre><code>{source}</code></pre>
		</details>
	{:else if error}
		<p role="alert" class="text-[length:var(--type-caption)] text-[var(--ds-danger)]">Could not draw this diagram: {error}</p>
		<pre><code>{source}</code></pre>
	{:else}
		<p role="status" class="text-[length:var(--type-caption)] text-muted-foreground">Drawing the diagram…</p>
	{/if}
	<dialog
		bind:this={dialog}
		class="m-auto h-[85vh] w-[90vw] max-w-none rounded-lg border bg-background p-4 text-foreground backdrop:bg-black/50"
		aria-label="Diagram"
		onclose={() => (open = false)}
	>
		<div class="flex h-full flex-col gap-2">
			<div class="flex items-center justify-between">
				<span class="font-medium">{frame?.name ?? 'Diagram'}</span>
				<button type="button" class="{btn('ghost')} {tap}" onclick={() => dialog?.close()}>Close</button>
			</div>
			<div class="min-h-0 flex-1">
				{#if open && frame}<DiagramCanvas svg={frame.svg} {source} mode="expanded" />{/if}
			</div>
		</div>
	</dialog>
</figure>
