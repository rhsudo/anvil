<!--
	The Guide tab: the PR read as ordered sections, written by pi (plannotator's guided review, with the donor's noise
	reduction, file filters and styles). Setup before the first guide; then each section's prose beside its files'
	diffs, drawn by the same components as Changes; a Reviewed tick per section; everything not placed at the end.
-->
<script lang="ts">
	import { fences } from './diagrams/fences.ts';
	import { ConnectError } from '@connectrpc/connect';
	import { guide } from '#lib/api.ts';
	import DiffLayoutBar from '#lib/DiffLayoutBar.svelte';
	import PiLog from '#lib/PiLog.svelte';
	import AdapterHint from '#lib/AdapterHint.svelte';
	import Editor from '#lib/Editor.svelte';
	import { markJump } from '#lib/here.ts';
	import { startRequest } from '#lib/optimistic.ts';
	import type { Place } from '#lib/review.svelte.ts';
	import { tick as rendered } from 'svelte';
	import { btn, fieldLabel, input, PaneTitle, SegmentedControl, SelectField } from '@anvil/design-system';
	import ChangesDiff from '#lib/ChangesDiff.svelte';
	import SvgIllustration from '#lib/illustration/SvgIllustration.svelte';
	import DiffFileHeader from '#lib/DiffFileHeader.svelte';
	import type { Evidence, GetSetupResponse, GuideOptions, WatchGuideResponse } from '../client/anvil/v1/guide_pb.ts';
	import type { PrFile } from '../client/anvil/v1/pr_pb.ts';
	import type { PrRef } from '#lib/review.svelte.ts';

	let {
		prRef,
		files,
		mark = $bindable({})
	}: {
		prRef: PrRef;
		files: PrFile[];
		/** For the tab: a dot while the guide writes or once it is written; none while the reader sets up a new one. */
		mark?: { dot?: 'ready' | 'running' };
	} = $props();

	const STYLES = [
		['concise', 'Concise'],
		['in-depth', 'In depth'],
		['educational', 'Educational'],
		['custom', 'Custom']
	] as const;
	/** What each style asks of pi, in brief (the prompt's words are in crates/core/src/ai/guide_options.rs). */
	const STYLE_HELP: Record<string, string> = {
		concise: 'The main behaviour changes, why they matter, and the essential code. Only the sections needed; no background or incidental detail.',
		'in-depth': 'Everything that matters: interactions, edge cases, failure paths and tradeoffs, a section per mechanism.',
		educational: 'For a reader new to this area: the concepts and the reasoning behind the code, with examples tied to it.',
		custom: 'Your own instructions decide which sections it writes and how deep it goes.'
	};
	const caption = 'text-[length:var(--type-caption)] text-muted-foreground';

	let gs = $state<WatchGuideResponse | undefined>();
	let watchError = $state('');
	let setup = $state<GetSetupResponse | undefined>();
	let setupError = $state('');
	let options = $state<GuideOptions | undefined>();
	let extensions = $state('');
	/** The setup form, shown before a first guide and on Regenerate. */
	let editing = $state(false);
	let actionError = $state('');
	/** Reviewed ticks on their way: section → the state shown meanwhile, or why it failed. */
	let ticks = $state<Record<number, { reviewed: boolean; error: string }>>({});
	let now = $state(Date.now());

	// The guide state, followed while the page is: the tab's dot reads it too.
	$effect(() => {
		void prRef;
		const abort = new AbortController();
		watchError = '';
		void (async () => {
			try {
				for await (const s of guide.watchGuide({ pr: prRef }, { signal: abort.signal })) gs = s;
			} catch (e) {
				if (!abort.signal.aborted) watchError = ConnectError.from(e).rawMessage;
			}
		})();
		return () => abort.abort();
	});

	const current = $derived(gs?.guide);
	const writing = $derived(gs?.state.case === 'writing' ? gs.state.value : undefined);
	$effect(() => {
		mark = { dot: writing ? 'running' : current && !editing ? 'ready' : undefined };
	});
	const showSetup = $derived(!!gs && !writing && (editing || !current));

	// Another PR on the same page: its own setup.
	$effect(() => {
		void prRef;
		setup = options = undefined;
		extensions = '';
	});

	// The setup, read when it shows.
	$effect(() => {
		if (!showSetup || setup) return;
		setupError = '';
		guide.getSetup({ pr: prRef }).then(
			(s) => {
				setup = s;
				options = s.options;
				extensions = s.options?.hiddenExtensions.join(' ') ?? '';
			},
			(e) => (setupError = ConnectError.from(e).rawMessage)
		);
	});

	// The writing clock.
	$effect(() => {
		if (!writing) return;
		const t = setInterval(() => (now = Date.now()), 1000);
		return () => clearInterval(t);
	});
	const elapsed = $derived.by(() => {
		const s = Math.max(0, Math.floor((now - Number(writing?.startedMs ?? 0)) / 1000));
		return `${Math.floor(s / 60)}:${String(s % 60).padStart(2, '0')}`;
	});

	const chosen = $derived(setup?.models.find((m) => m.model?.id === options?.model));
	const levels = $derived(chosen?.model?.thinking ?? []);
	const tokens = (n: bigint) => (n >= 1000n ? `${n / 1000n}k` : String(n));

	async function generate() {
		if (!options) return;
		actionError = '';
		const o = { ...options, hiddenExtensions: extensions.split(/[\s,]+/).filter(Boolean), thinking: levels.includes(options.thinking) ? options.thinking : (levels[0] ?? '') };
		try {
			await guide.generate({ pr: prRef, options: o });
			editing = false;
			setup = undefined;
		} catch (e) {
			actionError = ConnectError.from(e).rawMessage;
		}
	}

	async function cancel() {
		actionError = '';
		try {
			await guide.cancel({ pr: prRef });
		} catch (e) {
			actionError = ConnectError.from(e).rawMessage;
		}
	}

	function reviewed(i: number) {
		return ticks[i]?.reviewed ?? current?.sections[i]?.reviewed ?? false;
	}
	function toggle(i: number) {
		const next = !reviewed(i);
		ticks[i] = { reviewed: next, error: '' };
		startRequest(
			() => guide.setReviewed({ pr: prRef, section: i, reviewed: next }),
			(s, error) => s === 'failed' && (ticks[i] = { reviewed: next, error }),
			() => delete ticks[i]
		);
	}
	/** A section folds to one row with its caret; a reviewed one folds by itself until the reader opens it again. */
	let opened = $state<Record<number, boolean>>({});
	const folded = (i: number) => !(opened[i] ?? !reviewed(i));
	const fileOf = (path: string) => files.find((f) => f.path === path);

	// Diffs fold here apart from Viewed (that is review state, the Changes tab's): open or folded per section and file,
	// starting as the reader chose ("Start collapsed", kept in the browser).
	const START = 'anvil.guide.startCollapsed';
	let startCollapsed = $state(globalThis.localStorage?.getItem(START) === '1');
	function setStartCollapsed(on: boolean) {
		startCollapsed = on;
		localStorage.setItem(START, on ? '1' : '0');
	}
	let shown = $state<Record<string, boolean>>({});
	const isOpen = (key: string) => shown[key] ?? !startCollapsed;
	const keysOf = (i: number) => current?.sections[i]?.files.map((f) => `${i}:${f.path}`) ?? [];
	const allKeys = $derived((current?.sections ?? []).flatMap((_, i) => keysOf(i)));
	const anyOpen = $derived(allKeys.some(isOpen));
	const sectionsOpen = $derived((current?.sections ?? []).some((_, i) => !folded(i)));
	const setSections = (open: boolean) => {
		for (let i = 0; i < (current?.sections.length ?? 0); i++) opened[i] = open;
	};
	const setAll = (keys: string[], open: boolean) => {
		for (const k of keys) shown[k] = open;
	};
	/** Goes to a file's diff in the guide, or to one of its symbols (a file folded as Viewed opens first), and marks it,
	 * as Changes does. */
	/** A picture's evidence: its line in the section's diff. */
	const showCode = (e: Evidence) => void jump(e.filePath, { side: 'after', line: e.startLine, end: e.startLine });
	async function jump(path: string, row?: Place) {
		const keys = (current?.sections ?? []).flatMap((s, i) => (s.files.some((f) => f.path === path) ? [`${i}:${path}`] : []));
		if (row && keys.some((k) => !isOpen(k))) {
			for (const k of keys) shown[k] = true;
			await rendered();
		}
		const card = document.querySelector(`[data-guide-file="${CSS.escape(path)}"]`);
		if (!card) return;
		if (row && row.side === 'after' && markJump(card, row.line, Math.max(row.line, row.end))) return;
		card.scrollIntoView({ block: 'start' });
	}
	/** The guide header's height, and each open section's bar's: what sticks above a section's narrative and diffs. */
	let headH = $state(0);
	/** A section bar's height: the file headers stick below it. */
	const BAR = 44;
	/** What pi did: its saved session, shown when asked for. */
	let workOpen = $state(false);
	const position = (i: number) => `${String(i + 1).padStart(2, '0')} / ${String(current?.sections.length ?? 0).padStart(2, '0')}`;
	/** The head with its hashes shortened to 7: a commit id, or a local review's "worktree@<state>". */
	const head = (sha: string) => sha.replace(/[0-9a-f]{8,}/g, (h) => h.slice(0, 7));
	const reviewedCount = $derived(current?.sections.filter((_, i) => reviewed(i)).length ?? 0);
	/** Pictures (G8): how many the guide planned, and the sections still drawing, in the order the server draws them. */
	const planned = $derived(current?.sections.filter((s) => s.picture).length ?? 0);
	const drawing = $derived(current?.sections.flatMap((s, i) => (s.picture?.state.case === 'drawing' ? [i] : [])) ?? []);
	/** Pictures whose drawing stopped before it finished (Anvil stopped, Cancel): Draw again draws them. */
	const stopped = $derived(current?.sections.filter((s) => s.picture?.stopped).length ?? 0);

	let redrawing = $state(false);
	async function drawAgain() {
		actionError = '';
		redrawing = true;
		try {
			await guide.drawPictures({ pr: prRef });
		} catch (e) {
			actionError = ConnectError.from(e).rawMessage;
		} finally {
			redrawing = false;
		}
	}
	const written = $derived(current ? new Date(Number(current.writtenMs)).toLocaleString() : '');
	/** A file's card in its section, brought into view from the section's file list. */
	const fileId = (i: number, path: string) => `guide-${i + 1}-${path.replace(/[^A-Za-z0-9]+/g, '-')}`;
	const name = (path: string) => path.slice(path.lastIndexOf('/') + 1);
	const dir = (path: string) => path.slice(0, Math.max(0, path.lastIndexOf('/')));
</script>

<!-- A section's Reviewed tick as a pill: a ring to fill, then green with its check. Still a checkbox to the keyboard and a screen reader. -->
<!-- An on/off setup option, drawn as the sections' Reviewed pill, square. -->
{#snippet pill(text: string, on: boolean, set: (on: boolean) => void)}
	<label
		class="flex shrink-0 cursor-pointer items-center gap-1.5 self-start border px-2.5 py-1 text-[11.5px] font-medium transition-colors select-none has-focus-visible:outline-2 has-focus-visible:outline-offset-2 has-focus-visible:outline-[var(--ring)] {on
			? 'border-[var(--ds-success)]/40 bg-[var(--ds-success)]/15 text-[var(--ds-success)] hover:bg-[var(--ds-success)]/25'
			: 'border-border text-muted-foreground hover:border-foreground/30 hover:bg-muted hover:text-foreground'}"
	>
		<input type="checkbox" class="sr-only" checked={on} onchange={(e) => set(e.currentTarget.checked)} />
		<span class="grid size-3.5 place-content-center rounded-full border-[1.5px] {on ? 'border-transparent bg-[var(--ds-success)] text-[var(--background)]' : 'border-current'}" aria-hidden="true">
			{#if on}<svg class="size-2.5" viewBox="0 0 16 16" fill="none" stroke="currentColor" stroke-width="2.5" stroke-linecap="round" stroke-linejoin="round"><path d="m3.5 8.5 3 3 6-7" /></svg>{/if}
		</span>
		{text}
	</label>
{/snippet}

{#snippet reviewedToggle(i: number, done: boolean)}
	<label
		class="flex shrink-0 cursor-pointer items-center gap-1.5 rounded-full border px-2.5 py-1 text-[11.5px] font-medium transition-colors select-none has-focus-visible:outline-2 has-focus-visible:outline-offset-2 has-focus-visible:outline-[var(--ring)] {done
			? 'border-[var(--ds-success)]/40 bg-[var(--ds-success)]/15 text-[var(--ds-success)] hover:bg-[var(--ds-success)]/25'
			: 'border-border text-muted-foreground hover:border-foreground/30 hover:bg-muted hover:text-foreground'}"
	>
		<input type="checkbox" class="sr-only" checked={done} aria-busy={!!ticks[i] && !ticks[i].error} onchange={() => toggle(i)} />
		<span class="grid size-3.5 place-content-center rounded-full border-[1.5px] {done ? 'border-transparent bg-[var(--ds-success)] text-[var(--background)]' : 'border-current'}" aria-hidden="true">
			{#if done}<svg class="size-2.5" viewBox="0 0 16 16" fill="none" stroke="currentColor" stroke-width="2.5" stroke-linecap="round" stroke-linejoin="round"><path d="m3.5 8.5 3 3 6-7" /></svg>{/if}
		</span>
		{done ? 'Reviewed' : 'Mark reviewed'}
	</label>
{/snippet}

<div class="flex min-h-0 flex-1 flex-col">
<div class="flex min-h-0 flex-1 flex-col gap-3 overflow-y-auto px-6 pt-4 {writing ? 'pb-3' : 'pb-6'}" data-testid="guide">
	{#if watchError}
		<p role="alert" class="text-[var(--ds-danger)]">{watchError}</p>
	{:else if !gs}
		<p class={caption} role="status">Reading the guide…</p>
	{/if}

	{#if writing}
		<div class="flex min-h-0 flex-1 flex-col gap-3 rounded-lg border border-border/50 bg-card px-4 py-3">
			<div class="flex items-center gap-3" role="status">
				{#if writing.waiting}<span>Waiting for the model ({writing.model})…</span>{:else}<span>Writing the guide with {writing.model}… <span class="font-mono tabular-nums">{elapsed}</span></span>{/if}
				<button type="button" class="{btn()} ml-auto" onclick={cancel}>Cancel</button>
			</div>
			{#if writing.chatId}{#key writing.chatId}<PiLog chatId={writing.chatId} fill />{/key}{/if}
		</div>
	{:else if gs?.state.case === 'failed'}
		<div class="rounded-md border border-[var(--ds-danger-border)] bg-[var(--ds-danger-bg)] px-4 py-3" role="alert">
			<p class="text-[var(--ds-danger)]">The guide was not written. {gs.state.value.message}</p>
			{#if gs.state.value.chatId}
				<details class="mt-2 {caption}">
					<summary class="cursor-pointer">What pi did</summary>
					<div class="mt-2"><PiLog chatId={gs.state.value.chatId} model={gs.state.value.model} /></div>
				</details>
			{:else if gs.state.value.answer}
				<details class="mt-2 {caption}">
					<summary class="cursor-pointer">What pi answered</summary>
					<pre class="mt-1 h-64 overflow-x-hidden overflow-y-auto font-code text-[11.5px] whitespace-pre-wrap [overflow-wrap:anywhere]">{gs.state.value.answer}</pre>
				</details>
			{/if}
		</div>
	{:else if gs?.state.case === 'tooLarge'}
		<p class="rounded-md border border-[var(--ds-warning-border)] bg-[var(--ds-warning-bg)] px-4 py-3" role="alert">
			This PR is about {tokens(gs.state.value.promptTokens)} tokens; {gs.state.value.model} takes {tokens(gs.state.value.limit)}. Pick a larger model,
			or leave more files out.
		</p>
	{/if}
	{#if actionError}<p role="alert" class="text-[var(--ds-danger)]">{actionError}</p>{/if}

	{#if showSetup}
		<form
			class="flex max-w-2xl flex-col gap-3 rounded-md border bg-card p-4"
			aria-label="Guide setup"
			onsubmit={(e) => {
				e.preventDefault();
				void generate();
			}}
		>
			<h2 class="font-medium">{current ? 'Write a new guide' : 'Write a guide for this PR'}</h2>
			<p class={caption}>pi reads the changes and orders them into sections: the heart of the change first, glue last.</p>
			{#if setupError}<p role="alert" class="text-[var(--ds-danger)]">{setupError}</p>{/if}
			{#if setup?.unavailable}<AdapterHint text="Guides are off: no model is set up." section="ai" caption={setup.unavailable} />{/if}
			{#if !setup && !setupError}<p class={caption} role="status">Reading the PR…</p>{/if}
			{#if options && setup && !setup.unavailable}
				<div class="flex flex-col gap-1.5">
					<span class={fieldLabel}>Style</span>
					<div class="self-start"><SegmentedControl label="Style" bind:value={options.style} items={STYLES.map(([id, label]) => ({ id, label }))} /></div>
					<p class={caption}>{STYLE_HELP[options.style] ?? ''}</p>
				</div>
				{#if options.style === 'custom'}
					<Editor bind:value={options.customInstructions} label="Custom instructions" placeholder="What the guide should cover, and how deep. Markdown." />
				{/if}
				{@const o = options}
				<div class="flex flex-col gap-1.5">
					<span class={fieldLabel}>Options</span>
					<div class="flex flex-col gap-1.5">
						{@render pill('Leave out noise (whitespace, formatting, comments, widened imports)', o.reduceNoise, (v) => (o.reduceNoise = v))}
						{@render pill('Leave out generated files', o.excludeGenerated, (v) => (o.excludeGenerated = v))}
						{@render pill('Leave out tests', o.excludeTests, (v) => (o.excludeTests = v))}
						{@render pill('Draw pictures', o.drawPictures, (v) => (o.drawPictures = v))}
					</div>
				</div>
				<p class="-mt-1 text-[length:var(--type-caption)] text-muted-foreground">Draw pictures: 
					After the guide is written, one section at a time, in the background. Each takes several minutes; the guide's header shows
					progress.
				</p>
				<label class="flex flex-col gap-1">
					<span class={fieldLabel}>Leave out extensions</span>
					<input class={input} placeholder=".md .snap" bind:value={extensions} />
				</label>
				<div class="flex flex-wrap gap-3">
					<div class="min-w-56">
						<SelectField
							label="Model"
							bind:value={options.model}
							options={setup.models.map((m) => ({
								value: m.model?.id ?? '',
								label: `${m.model?.name ?? ''}${m.model?.contextWindow ? ` · ${tokens(m.model.contextWindow)}` : ''}${m.tooLarge ? ' · too small' : ''}`,
								disabled: !!m.tooLarge
							}))}
						/>
					</div>
					<div class="w-32"><SelectField label="Thinking" bind:value={options.thinking} disabled={!levels.length} options={levels.map((l) => ({ value: l, label: l }))} /></div>
				</div>
				{#if chosen?.tooLarge}<p class="text-[var(--ds-warning)]">{chosen.tooLarge}</p>{/if}
				<div class="flex gap-2">
					<button type="submit" class={btn('primary')} disabled={!chosen || !!chosen.tooLarge}>Generate</button>
					{#if current}<button type="button" class={btn('ghost')} onclick={() => (editing = false)}>Back to the guide</button>{/if}
				</div>
			{/if}
		</form>
	{/if}

	{#if current && !editing && !writing}
		<!-- The guide's header stays at the top; each open section's bar sticks under it, and the file and hunk headers
		     under that (--diff-top). -->
		<!-- Opaque across the tab's side padding, and over the 16px above it (before:), so nothing scrolls into view around it. -->
		<header class="sticky top-0 z-40 -mx-6 -mt-px flex flex-col bg-background px-6 pt-px before:absolute before:inset-x-0 before:bottom-full before:h-4 before:bg-background" bind:offsetHeight={headH}>
			<div class="max-w-[72ch]">
				<h2 class="text-[22px] font-semibold tracking-tight [text-wrap:balance]">{current.title}</h2>
				{#if current.intent}<p class="mt-1.5 text-[13px] leading-relaxed text-muted-foreground">{current.intent}</p>{/if}
				<p class="mt-2 flex flex-wrap items-center gap-x-2 gap-y-1.5 font-mono text-[11px] text-muted-foreground/70">
					<span>{reviewedCount}/{current.sections.length} reviewed</span>
					<span>·</span><span>{current.model}</span>
					<span>·</span><span>{written}</span>
					<span>·</span><span>{head(current.headSha)}</span>
					{#if drawing.length}
						<span>·</span>
						<span class="rounded border border-border px-1.5 text-foreground/80" role="status" data-testid="pictures-progress"
							>Pictures: {planned - drawing.length} of {planned} done, drawing “{current.sections[drawing[0]].title}”</span
						>
						<button type="button" class="underline hover:text-foreground" onclick={cancel}>Stop</button>
					{:else if stopped}
						<span>·</span>
						<span class="rounded border border-border px-1.5 text-foreground/80" data-testid="pictures-stopped"
							>{stopped} {stopped === 1 ? 'picture' : 'pictures'} stopped before {stopped === 1 ? 'it' : 'they'} finished</span
						>
						<button type="button" class="underline hover:text-foreground disabled:opacity-50" disabled={redrawing} onclick={drawAgain}>Draw again</button>
					{/if}
					{#if current.stale}
						<span class="rounded border border-[var(--ds-warning-border)] bg-[var(--ds-warning-bg)] px-1.5 text-[var(--ds-warning)]" role="status"
							>older head: new commits are not in it</span
						>
					{/if}
				</p>
			</div>
			<!-- The guide's tools, as the Changes tab's Diff bar: flush across the tab, between the guide's header and its sections. -->
			<div class="-mx-6 mt-4 border-t border-[var(--ds-line)] [&>*]:h-auto [&>*]:py-1.5">
				<PaneTitle title="Guide">
					<div class="flex items-center gap-1.5 font-sans text-[length:var(--type-control)] font-normal tracking-normal normal-case text-foreground">
						<DiffLayoutBar />
						<button type="button" class={btn()} onclick={() => setSections(!sectionsOpen)}>{sectionsOpen ? 'Collapse sections' : 'Expand sections'}</button>
						<button type="button" class={btn()} onclick={() => setAll(allKeys, !anyOpen)}>{anyOpen ? 'Collapse files' : 'Expand files'}</button>
						<button type="button" class={btn()} aria-pressed={startCollapsed} title="Open every guide with its diffs folded" onclick={() => setStartCollapsed(!startCollapsed)}
							>{startCollapsed ? '✓ ' : ''}Start collapsed</button
						>
						<button type="button" class={btn()} onclick={() => ((setup = undefined), (editing = true))}>Regenerate</button>
					</div>
				</PaneTitle>
			</div>
		</header>

		<div class="-mx-6 -mt-3 flex flex-col" style="--guide-top: {Math.max(0, headH - 1)}px">
			{#each current.sections as s, i (i)}
				{@const done = reviewed(i)}
				{#if folded(i)}
					<!-- A folded section: its bar as when open (title, position, Reviewed, caret), the caret pointing right. -->
					<div
						class="flex h-11 items-center gap-3 border-b border-border/50 bg-[color-mix(in_oklab,var(--card)_92%,var(--muted))] px-4 md:px-6"
						data-testid="guide-section"
						aria-label={s.title}
					>
						<button type="button" class="flex min-w-0 flex-1 items-center gap-3 text-left" onclick={() => (opened[i] = true)}>
							<span class="min-w-0 flex-1 truncate text-[15px] font-semibold text-foreground/70">{s.title}</span>
							<span class="shrink-0 text-[11px] text-muted-foreground/60">{s.files.length} {s.files.length === 1 ? 'file' : 'files'}</span>
						</button>
						<span class="shrink-0 font-mono text-[11px] text-muted-foreground/60">{position(i)}</span>
						{@render reviewedToggle(i, done)}
						<button type="button" class="grid size-6 shrink-0 place-content-center rounded text-muted-foreground hover:bg-muted hover:text-foreground" aria-label="Open {s.title}" aria-expanded="false" onclick={() => (opened[i] = true)}>
							<svg class="size-3.5 -rotate-90" viewBox="0 0 16 16" fill="none" stroke="currentColor" stroke-width="1.5" aria-hidden="true"><path d="m4 6 4 4 4-4" /></svg>
						</button>
					</div>
				{:else}
					<section aria-label={s.title} data-testid="guide-section">
						<div class="sticky top-[var(--guide-top)] z-30 flex h-11 items-center gap-3 border-b border-border/40 bg-card px-4 md:px-6">
							<h3 class="min-w-0 flex-1 truncate text-[15px] font-semibold" title={s.title}>{s.title}</h3>
							{#if s.files.length}
								<button type="button" class="shrink-0 rounded px-1.5 py-0.5 text-[11.5px] text-muted-foreground hover:bg-muted hover:text-foreground" onclick={() => setAll(keysOf(i), !keysOf(i).some(isOpen))}
									>{keysOf(i).some(isOpen) ? 'Collapse files' : 'Expand files'}</button
								>
							{/if}
							<span class="shrink-0 font-mono text-[11px] text-muted-foreground/60">{position(i)}</span>
							{@render reviewedToggle(i, done)}
							<button type="button" class="grid size-6 shrink-0 place-content-center rounded text-muted-foreground hover:bg-muted hover:text-foreground" aria-label="Fold {s.title}" aria-expanded="true" onclick={() => (opened[i] = false)}>
								<svg class="size-3.5" viewBox="0 0 16 16" fill="none" stroke="currentColor" stroke-width="1.5" aria-hidden="true"><path d="m4 6 4 4 4-4" /></svg>
							</button>
						</div>
						<div class="border-b border-border/50 bg-card" style="--diff-top: calc(var(--guide-top) + {BAR}px)">
						{#if ticks[i]?.error}<p role="alert" class="px-6 pt-2 text-[11.5px] text-[var(--ds-danger)]">Not saved: {ticks[i].error}</p>{/if}
						<div class="md:grid md:grid-cols-[minmax(260px,36%)_minmax(0,1fr)] lg:grid-cols-[440px_minmax(0,1fr)]">
							<div class="border-b border-border/40 md:border-r md:border-b-0">
								<div
									class="px-4 py-4 md:sticky md:top-[var(--diff-top)] md:flex md:max-h-[calc(100dvh-var(--diff-top)-1rem)] md:flex-col md:overflow-y-auto md:px-6 md:py-5"
								>
									{#if s.picture?.state.case === 'ready'}
										<SvgIllustration
											illustration={s.picture.state.value}
											onshowcode={showCode}
										/>
									{:else if s.picture?.state.case === 'drawing'}
										{@const ahead = drawing.indexOf(i)}
										<div
											class="mb-4 flex aspect-[560/300] w-full flex-col items-center justify-center gap-1 rounded-md border border-dashed border-border bg-muted/40 px-4 text-center text-[13px] text-muted-foreground"
											role="status"
											data-testid="picture-drawing"
										>
											{#if ahead === 0}
												<span class="animate-pulse font-medium text-foreground/80">Drawing this picture now…</span>
												<span class="text-[length:var(--type-caption)]">Several model calls (draw, check, critique); it can take minutes.</span>
											{:else}
												<span class="font-medium">Picture waiting to be drawn</span>
												<span class="text-[length:var(--type-caption)]">{ahead} {ahead === 1 ? 'picture' : 'pictures'} ahead of it.</span>
											{/if}
										</div>
									{:else if s.picture?.state.case === 'omitted'}
										<details class="mb-4 text-[length:var(--type-caption)] text-muted-foreground" data-testid="picture-omitted">
											<summary class="cursor-pointer">No picture</summary>
											<p>{s.picture.state.value}</p>
										</details>
									{/if}
									<!-- eslint-disable-next-line svelte/no-at-html-tags -- rendered and sanitized on the server (crates/core/src/markdown.rs) -->
									<div {@attach fences} class="anvil-markdown text-[13.5px] text-muted-foreground">{@html s.overviewHtml}</div>
									<ul class="mt-5 space-y-1.5">
										{#each s.files as gf (gf.path)}
											{@const f = fileOf(gf.path)}
											<li>
												<a
													href="#{fileId(i, gf.path)}"
													onclick={() => (shown[`${i}:${gf.path}`] = true)}
													class="flex w-full items-center gap-2 rounded-md border border-border/50 bg-background px-2.5 py-1.5 hover:border-border"
													title={gf.summary ? `${gf.path}\n\n${gf.summary}` : gf.path}
												>
													<span class="truncate font-mono text-[11px] font-medium">{name(gf.path)}</span>
													<span class="min-w-0 flex-1 truncate font-mono text-[10px] text-muted-foreground/60">{dir(gf.path)}</span>
													{#if f}
														<span class="ml-auto shrink-0 font-mono text-[10px]"
															>{#if f.additions}<span class="text-[color:var(--code-added)]">+{f.additions}</span>{/if}
															{#if f.deletions}<span class="text-[color:var(--code-deleted)]">-{f.deletions}</span>{/if}</span
														>
													{:else}
														<span class="shrink-0 font-mono text-[9px] tracking-wider text-muted-foreground/50 uppercase">outdated</span>
													{/if}
												</a>
											</li>
										{/each}
									</ul>
								</div>
							</div>
							<div class="flex min-w-0 flex-col gap-4 bg-muted/[0.07] px-1.5 py-3 md:px-4 md:py-4">
								{#each s.files as gf (gf.path)}
									{@const f = fileOf(gf.path)}
									<div id={fileId(i, gf.path)} class="scroll-mt-[calc(var(--diff-top)+0.5rem)]">
										{#if gf.summary}<p class="mb-1.5 px-1 {caption}">{gf.summary}</p>{/if}
										{#if f}
											{@const key = `${i}:${f.path}`}
											<div class="overflow-clip rounded-md border border-black/40" aria-label={f.path} data-guide-file={f.path}>
												<DiffFileHeader {prRef} file={f} fold={{ open: isOpen(key), toggle: () => (shown[key] = !isOpen(key)) }} />
												{#if isOpen(key)}<ChangesDiff {prRef} file={f} onjump={jump} />{/if}
											</div>
										{:else}
											<p class={caption}>{gf.path} is not in the PR's current changes.</p>
										{/if}
									</div>
								{/each}
							</div>
						</div>
						</div>
					</section>
				{/if}
			{/each}

			{#if current.chatId}
				<!-- A section of its own, as the others: folded at first, its log's height the reader's to drag. -->
				<details class="group border-b border-border/50 bg-card" ontoggle={(e) => (workOpen ||= e.currentTarget.open)}>
					<summary class="flex h-11 cursor-pointer list-none items-center gap-3 px-4 hover:bg-muted/40 md:px-6 [&::-webkit-details-marker]:hidden">
						<span class="min-w-0 flex-1 truncate text-[15px] font-semibold text-foreground/70">What pi did</span>
						<span class="shrink-0 text-[11px] text-muted-foreground/60">{current.model}</span>
						<span class="grid size-6 shrink-0 place-content-center text-muted-foreground" aria-hidden="true"
							><svg class="size-3.5 -rotate-90 transition-transform group-open:rotate-0" viewBox="0 0 16 16" fill="none" stroke="currentColor" stroke-width="1.5"><path d="m4 6 4 4 4-4" /></svg></span
						>
					</summary>
					{#if workOpen}<PiLog chatId={current.chatId} model={current.model} flush />{/if}
				</details>
			{/if}

			{#if current.unplaced.length}
				<section class="border-b border-border/50 bg-card px-6 py-5" aria-label="Everything else">
					<h3 class="text-[15px] font-semibold">Everything else</h3>
					<p class="mt-1 {caption}">Changed files the guide does not walk through, and why.</p>
					<ul class="mt-3 space-y-1">
						{#each current.unplaced as u (u.path)}
							<li class="font-mono text-[11.5px]">{u.path} <span class="text-muted-foreground">· {u.reason}</span></li>
						{/each}
					</ul>
				</section>
			{/if}
			{#if current.leftOut.length}
				<details class={caption}>
					<summary class="cursor-pointer">{current.leftOut.length} {current.leftOut.length === 1 ? 'hunk' : 'hunks'} left out of the prompt as noise</summary>
					<ul class="mt-1 space-y-0.5 font-mono text-[11.5px]">
						{#each current.leftOut as l (l.label)}<li>{l.label} · {l.reason}</li>{/each}
					</ul>
				</details>
			{/if}
		</div>
	{/if}
</div>
</div>
