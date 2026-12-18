<!--
	The Review tab (G14b): an AI code review, ported 1:1 from Plannotator's pi review. pi reviews the PR or the local
	review in a checkout (every tool but edit and write); its findings become the reader's drafts, under their lines in
	Changes. The tab runs it (model, thinking, Standard or Deep), shows its progress and verdict, lists the findings by
	severity, and copies every draft as Plannotator's Markdown.
-->
<script lang="ts">
	import { ConnectError } from '@connectrpc/connect';
	import { aiReview } from '#lib/api.ts';
	import ChatView from '#lib/ChatView.svelte';
	import AdapterHint from '#lib/AdapterHint.svelte';
	import { commentable, comments, isLocal, loadThreads } from '#lib/comments.svelte.ts';
	import { btn, fieldLabel, SelectField } from '@anvil/design-system';
	import type { PrRef } from '#lib/review.svelte.ts';
	import type { AiReviewOptions, GetAiReviewSetupResponse, WatchAiReviewResponse } from '../client/anvil/v1/ai_review_pb.ts';
	import type { ReviewDraft } from '../client/anvil/v1/pr_pb.ts';

	let {
		prRef,
		open,
		onjump,
		mark = $bindable({})
	}: {
		prRef: PrRef;
		/** The tab is showing. */
		open: boolean;
		/** Opens Changes at a finding's lines. */
		onjump: (path: string, start: number, end: number) => void;
		/** For the tab: a dot while a review runs, then its findings' count. */
		mark?: { dot?: 'running'; count?: number };
	} = $props();

	const caption = 'text-[length:var(--type-caption)] text-muted-foreground';
	/** Each severity's dot, as plannotator marks its findings. */
	const DOT: Record<string, string> = { important: 'bg-[var(--ds-danger)]', nit: 'bg-[var(--ds-warning)]', pre_existing: 'bg-muted-foreground' };
	const ORDER: Record<string, number> = { important: 0, nit: 1, pre_existing: 2 };
	/** A finding's text in its problem and its "Fix: …", when the model wrote one. */
	const split = (body: string) => {
		const m = body.match(/^([\s\S]*?)\s*\bFix:\s*([\s\S]+)$/);
		return m ? { problem: m[1], fix: m[2] } : { problem: body, fix: '' };
	};

	let rs = $state<WatchAiReviewResponse | undefined>();
	let watchError = $state('');
	let setup = $state<GetAiReviewSetupResponse | undefined>();
	let setupError = $state('');
	let options = $state<AiReviewOptions | undefined>();
	let actionError = $state('');
	let copied = $state('');
	let now = $state(Date.now());
	/** The review and result whose drafts were last read: not reactive, a marker only. */
	let loaded = '';

	// The review's state, followed while the page is (the tab's count reads it too); a finished run's drafts are read again.
	$effect(() => {
		const ref = prRef;
		const abort = new AbortController();
		// Another review on the same page: none of the last one's verdict shows meanwhile.
		rs = undefined;
		watchError = copied = '';
		void (async () => {
			try {
				for await (const s of aiReview.watchAiReview({ pr: ref }, { signal: abort.signal })) {
					rs = s;
					// A result this tab has not read the drafts of (a run that ended while the tab was closed, too).
					const written = `${JSON.stringify(ref)}@${s.result?.writtenMs ?? ''}`;
					if (s.state.case !== 'running' && s.result && written !== loaded) {
						loaded = written;
						void loadThreads(ref);
					}
				}
			} catch (e) {
				if (!abort.signal.aborted) watchError = ConnectError.from(e).rawMessage;
			}
		})();
		return () => abort.abort();
	});

	// The setup (models, the last options), read when the tab opens on a review.
	$effect(() => {
		if (!open) return;
		const ref = prRef;
		setup = undefined;
		setupError = '';
		aiReview.getAiReviewSetup({ pr: ref }).then(
			(s) => {
				if (ref !== prRef) return;
				setup = s;
				options = s.options;
				// No model saved yet, or one pi no longer lists: the first it lists.
				if (options && !s.models.some((m) => m.id === options!.model)) options.model = s.models[0]?.id ?? '';
			},
			(e) => (setupError = ConnectError.from(e).rawMessage)
		);
	});

	const running = $derived(rs?.state.case === 'running' ? rs.state.value : undefined);
	const result = $derived(rs?.result);
	$effect(() => {
		mark = running ? { dot: 'running' } : result ? { count: result.important + result.nit + result.preExisting } : {};
	});

	$effect(() => {
		if (!running) return;
		const t = setInterval(() => (now = Date.now()), 1000);
		return () => clearInterval(t);
	});
	const elapsed = $derived.by(() => {
		const s = Math.max(0, Math.floor((now - Number(running?.startedMs ?? 0)) / 1000));
		return `${Math.floor(s / 60)}:${String(s % 60).padStart(2, '0')}`;
	});

	const chosen = $derived(setup?.models.find((m) => m.id === options?.model));
	const levels = $derived(chosen?.thinking ?? []);

	async function run() {
		if (!options) return;
		actionError = copied = '';
		const o = { ...options, thinking: levels.includes(options.thinking) ? options.thinking : (levels[0] ?? '') };
		try {
			await aiReview.startAiReview({ pr: prRef, options: o });
		} catch (e) {
			actionError = ConnectError.from(e).rawMessage;
		}
	}

	async function cancel() {
		actionError = '';
		try {
			await aiReview.cancelAiReview({ pr: prRef });
		} catch (e) {
			actionError = ConnectError.from(e).rawMessage;
		}
	}

	async function copy() {
		actionError = copied = '';
		try {
			const { text } = await aiReview.getReviewMarkdown({ pr: prRef });
			await navigator.clipboard.writeText(text);
			copied = 'Copied as Markdown.';
		} catch (e) {
			actionError = e instanceof Error && !(e instanceof ConnectError) ? e.message : ConnectError.from(e).rawMessage;
		}
	}

	/** The findings (drafts an AI review wrote, edited or not), and where each sits. */
	const findings = $derived((comments.data?.drafts ?? []).filter((d) => d.severity && !d.replyTo));
	const placed = (d: ReviewDraft) => !!d.path && d.line > 0 && commentable(d);
	const unplaced = $derived(findings.filter((d) => !placed(d)));
	/** One list: important first, then by file and line. */
	const sorted = $derived([...findings].sort((a, b) => (ORDER[a.severity] ?? 3) - (ORDER[b.severity] ?? 3) || a.path.localeCompare(b.path) || a.line - b.line));
	const lines = (d: ReviewDraft) => (d.line === 0 ? 'file' : d.startLine && d.startLine < d.line ? `L${d.startLine}–${d.line}` : `L${d.line}`);
	const written = $derived(result ? new Date(Number(result.writtenMs)).toLocaleString() : '');
</script>

<!-- Backticked spans as code chips; the rest as text. -->
{#snippet prose(text: string)}{#each text.split('`') as t, k (k)}{#if k % 2}<code>{t}</code>{:else}{t}{/if}{/each}{/snippet}

<!-- A finding as plannotator draws one: severity dot, file and lines, its text, the fix, then the reasoning. -->
{#snippet card(d: ReviewDraft, jump: boolean)}
	{@const { problem, fix } = split(d.body)}
	<svelte:element
		this={jump ? 'button' : 'div'}
		type={jump ? 'button' : undefined}
		role={jump ? undefined : 'group'}
		class="anvil-markdown block w-full rounded border border-border/40 bg-card px-4 py-3 text-left shadow-[0_1px_3px_rgba(0,0,0,0.06)] transition-all {jump
			? 'cursor-pointer hover:border-border/70 hover:shadow-[0_2px_6px_rgba(0,0,0,0.08)]'
			: ''}"
		onclick={jump ? () => onjump(d.path, d.startLine || d.line, d.line) : undefined}
		data-testid={jump ? 'finding' : 'unplaced-finding'}
	>
		<span class="flex items-center gap-2 text-[12px]">
			<span class="size-2 shrink-0 rounded-full {DOT[d.severity] ?? ''}" title={d.severity.replace('_', ' ')}></span>
			{#if d.path}
				<span class="truncate font-mono text-[var(--ds-brand)]">{d.path}</span>
				<span class="shrink-0 text-muted-foreground">{lines(d)}</span>
			{:else}<span class="shrink-0 font-mono text-[var(--ds-brand)]">general</span>{/if}
			{#if !jump}<span class="shrink-0 rounded bg-muted px-1 text-muted-foreground/80">not on the diff</span>{/if}
			{#if !d.ai}<span class="ml-auto shrink-0 text-muted-foreground">edited</span>{/if}
		</span>
		<span class="mt-1.5 block text-[12.5px] leading-relaxed text-foreground/80 [overflow-wrap:anywhere]">{@render prose(problem)}</span>
		{#if fix}<span class="mt-1.5 block text-[12.5px] leading-relaxed text-foreground/80 [overflow-wrap:anywhere]"
				><span class="mr-1.5 {fieldLabel}">Fix</span>{@render prose(fix)}</span
			>{/if}
		{#if d.reasoning}<span class="mt-2 block border-t border-border/30 pt-2 text-[12px] leading-relaxed text-muted-foreground/60 [overflow-wrap:anywhere]">{@render prose(d.reasoning)}</span>{/if}
	</svelte:element>
{/snippet}

<div class="flex min-h-0 flex-1 flex-col gap-3 overflow-y-auto {running ? 'pb-3' : 'pb-6'}" data-testid="ai-review">
	{#if watchError}<p role="alert" class="text-[var(--ds-danger)]">{watchError}</p>{/if}
	{#if setupError}<p role="alert" class="text-[var(--ds-danger)]">{setupError}</p>{/if}
	{#if setup?.unavailable}<AdapterHint text="AI reviews are off: no model is set up." section="ai" caption={setup.unavailable} />{/if}

	{#if running}
		<!-- The run takes the tab's whole height, as the guide's does while it writes. -->
		<div class="flex min-h-0 flex-1 flex-col gap-3 rounded-lg border border-border/50 bg-card px-4 py-3">
			<div class="flex items-center gap-3" role="status">
				{#if running.waiting}<span>Waiting for the model ({running.model})…</span>{:else}<span>Reviewing with {running.model}… <span class="font-mono tabular-nums">{elapsed}</span></span>{/if}
				<button type="button" class="{btn()} ml-auto" onclick={cancel}>Cancel</button>
			</div>
			<!-- pi's run as a chat: its thinking, each command and what it returned, its answer. Read only: Cancel stops it. -->
			{#if running.chatId}<div class="flex min-h-0 flex-1 flex-col">{#key running.chatId}<ChatView chatId={running.chatId} readonly />{/key}</div>{/if}
		</div>
	{:else if options && setup && !setup.unavailable}
		<form
			class="flex flex-wrap items-end gap-3 rounded-md border bg-card p-4"
			aria-label="AI review setup"
			onsubmit={(e) => {
				e.preventDefault();
				void run();
			}}
		>
			<div class="min-w-56">
				<SelectField label="Model" bind:value={options.model} options={setup.models.map((m) => ({ value: m.id, label: m.name }))} />
			</div>
			<div class="w-32"><SelectField label="Thinking" bind:value={options.thinking} disabled={!levels.length} options={levels.map((l) => ({ value: l, label: l }))} /></div>
			<div class="w-64">
				<SelectField
					label="Prompt"
					bind:value={options.prompt}
					options={[
						{ value: 'standard', label: 'Standard: one careful pass' },
						{ value: 'deep', label: 'Deep: four passes, then validation' }
					]}
				/>
			</div>
			<button type="submit" class={btn('primary')} disabled={!chosen}>{result ? 'Run again' : 'Run review'}</button>
			{#if setup.diffOnly}<p class="w-full text-[var(--ds-warning)]" role="status">{setup.diffOnly}</p>{/if}
			<p class="w-full {caption}">pi reads the checkout with every tool but edit and write, Bash included. Its findings become your drafts.</p>
		</form>
	{:else if !setup && !setupError}
		<p class={caption} role="status">Reading the review…</p>
	{/if}

	{#if rs?.state.case === 'failed'}
		<div class="rounded-md border border-[var(--ds-danger-border)] bg-[var(--ds-danger-bg)] px-4 py-3" role="alert">
			<p class="text-[var(--ds-danger)]">The review did not finish. {rs.state.value.message}</p>
			{#if rs.state.value.chatId}
				<details class="mt-2 {caption}">
					<summary class="cursor-pointer">What pi did</summary>
					<div class="mt-2 flex h-[65vh] flex-col"><ChatView chatId={rs.state.value.chatId} model={rs.state.value.model} readonly /></div>
				</details>
			{/if}
			{#if rs.state.value.answer}
				<details class="mt-2 {caption}">
					<summary class="cursor-pointer">What pi answered</summary>
					<pre class="mt-1 h-64 overflow-x-hidden overflow-y-auto font-code text-[11.5px] whitespace-pre-wrap [overflow-wrap:anywhere]">{rs.state.value.answer}</pre>
				</details>
			{/if}
		</div>
	{/if}
	{#if actionError}<p role="alert" class="text-[var(--ds-danger)]">{actionError}</p>{/if}

	<!-- While a run fills the tab, the last result waits under it: it comes back when the run ends or is cancelled. -->
	{#if result && !running}
		{@const ok = result.correctness === 'Correct'}
		<div class="flex flex-col gap-3 [&_code]:[box-decoration-break:clone]">
			<div class="rounded px-4 py-3 {ok ? 'bg-[var(--ds-success)]/5' : 'bg-[var(--ds-danger)]/5'}">
				<div class="flex flex-wrap items-baseline gap-2">
					<span class="text-[12.5px] font-semibold {ok ? 'text-[var(--ds-success)]' : 'text-[var(--ds-danger)]'}" data-testid="verdict">{result.correctness}</span>
					<span class="text-[12px] text-muted-foreground">Confidence {Math.round(result.confidence * 100)}%</span>
					{#if copied}<span class="ml-auto {caption}" role="status">{copied}</span>{/if}
					<button type="button" class="{btn()} {copied ? '' : 'ml-auto'}" onclick={copy}>Copy as Markdown</button>
				</div>
				{#if result.explanation}<p class="mt-1.5 text-[12.5px] leading-relaxed text-foreground/80">{result.explanation}</p>{/if}
				<p class="mt-2 font-mono text-[11px] text-muted-foreground/70">
					{result.model} · {result.prompt} · {written}
					{#if result.stale}
						<span class="ml-1 inline-block rounded border border-[var(--ds-warning-border)] whitespace-nowrap bg-[var(--ds-warning-bg)] px-1.5 text-[var(--ds-warning)]" role="status"
							>Written before the latest changes: run again</span
						>
					{/if}
				</p>
			</div>

			{#if findings.length}
				<div class="flex flex-wrap items-center gap-x-3 gap-y-1 text-[12px] text-muted-foreground">
					<span>{findings.length} {findings.length === 1 ? 'finding' : 'findings'}</span>
					<span class="ml-auto flex items-center gap-1"><span class="size-1.5 rounded-full {DOT.important}"></span> Important {result.important}</span>
					<span class="flex items-center gap-1"><span class="size-1.5 rounded-full {DOT.nit}"></span> Nit {result.nit}</span>
					<span class="flex items-center gap-1"><span class="size-1.5 rounded-full {DOT.pre_existing}"></span> Pre-existing {result.preExisting}</span>
				</div>
				{#if unplaced.length}
					<p class={caption}>
						“Not on the diff”: whole-file and general findings, and lines outside the diff. {isLocal() ? 'Copy as Markdown includes them.' : 'A Forgejo review adds them to its text.'}
					</p>
				{/if}
				<ul class="flex flex-col gap-2">
					{#each sorted as d (d.id)}<li>{@render card(d, placed(d))}</li>{/each}
				</ul>
			{/if}
		</div>
		{#if !findings.length}<p class={caption}>No findings. Drafts you deleted are gone from here too.</p>{/if}
	{/if}
</div>
