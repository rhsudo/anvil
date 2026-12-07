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
	import { commentable, comments, isLocal, loadThreads } from '#lib/comments.svelte.ts';
	import { btn, fieldLabel, input } from '@anvil/design-system';
	import type { PrRef } from '#lib/review.svelte.ts';
	import type { AiReviewOptions, GetAiReviewSetupResponse, WatchAiReviewResponse } from '../client/anvil/v1/ai_review_pb.ts';
	import type { ReviewDraft } from '../client/anvil/v1/pr_pb.ts';

	let {
		prRef,
		open,
		onjump
	}: {
		prRef: PrRef;
		/** The tab is showing. */
		open: boolean;
		/** Opens Changes at a finding's lines. */
		onjump: (path: string, start: number, end: number) => void;
	} = $props();

	const caption = 'text-[length:var(--type-caption)] text-muted-foreground';
	const SEVERITIES = [
		['important', 'Important'],
		['nit', 'Nits'],
		['pre_existing', 'Pre-existing']
	] as const;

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

	// The review's state, followed while the tab is open; a finished run's drafts are read again.
	$effect(() => {
		if (!open) return;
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
	const where = (d: ReviewDraft) =>
		!d.path ? 'General' : d.line === 0 ? d.path : `${d.path}:${d.startLine && d.startLine < d.line ? `${d.startLine}–${d.line}` : d.line}`;
	const unplaced = $derived(findings.filter((d) => !placed(d)));
	const written = $derived(result ? new Date(Number(result.writtenMs)).toLocaleString() : '');
</script>

<div class="flex min-h-0 flex-1 flex-col gap-3 overflow-y-auto pb-6" data-testid="ai-review">
	{#if watchError}<p role="alert" class="text-[var(--ds-danger)]">{watchError}</p>{/if}
	{#if setupError}<p role="alert" class="text-[var(--ds-danger)]">{setupError}</p>{/if}
	{#if setup?.unavailable}<p role="alert" class="text-[var(--ds-danger)]">{setup.unavailable}</p>{/if}

	{#if running}
		<div class="flex flex-col gap-3 rounded-lg border border-border/50 bg-card px-4 py-3">
			<div class="flex items-center gap-3" role="status">
				{#if running.waiting}<span>Waiting for the model ({running.model})…</span>{:else}<span>Reviewing with {running.model}… <span class="font-mono tabular-nums">{elapsed}</span></span>{/if}
				<button type="button" class="{btn()} ml-auto" onclick={cancel}>Cancel</button>
			</div>
			<!-- pi's run as a chat: its thinking, each command and what it returned, its answer. Read only: Cancel stops it. -->
			{#if running.chatId}<div class="flex h-[65vh] flex-col">{#key running.chatId}<ChatView chatId={running.chatId} readonly />{/key}</div>{/if}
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
			<label class="flex flex-col gap-1">
				<span class={fieldLabel}>Model</span>
				<select class={input} bind:value={options.model} aria-label="Model">
					{#each setup.models as m (m.id)}<option value={m.id}>{m.name}</option>{/each}
				</select>
			</label>
			<label class="flex flex-col gap-1">
				<span class={fieldLabel}>Thinking</span>
				<select class="{input} w-32" bind:value={options.thinking} disabled={!levels.length} aria-label="Thinking">
					{#each levels as l (l)}<option value={l}>{l}</option>{/each}
				</select>
			</label>
			<label class="flex flex-col gap-1">
				<span class={fieldLabel}>Prompt</span>
				<select class="{input} w-56" bind:value={options.prompt} aria-label="Prompt">
					<option value="standard">Standard: one careful pass</option>
					<option value="deep">Deep: four passes, then validation</option>
				</select>
			</label>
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

	{#if result}
		<header class="flex flex-wrap items-center gap-x-3 gap-y-1">
			<h2 class="text-[17px] font-semibold" data-testid="verdict">
				{result.correctness} · {result.important} important · {result.nit} nit · {result.preExisting} pre-existing · confidence {result.confidence.toFixed(1)}
			</h2>
			<button type="button" class="{btn()} ml-auto" onclick={copy}>Copy as Markdown</button>
			{#if copied}<span class={caption} role="status">{copied}</span>{/if}
			<p class="w-full font-mono text-[11px] text-muted-foreground/70">
				{result.model} · {result.prompt} · {written}
				{#if result.stale}
					<span class="ml-1 rounded border border-[var(--ds-warning-border)] bg-[var(--ds-warning-bg)] px-1.5 text-[var(--ds-warning)]" role="status"
						>Written before the latest changes: run again</span
					>
				{/if}
			</p>
			{#if result.explanation}<p class="w-full {caption}">{result.explanation}</p>{/if}
		</header>

		{#each SEVERITIES as [severity, title] (severity)}
			{@const list = findings.filter((d) => d.severity === severity && placed(d))}
			{#if list.length}
				<section aria-label={title}>
					<h3 class="{fieldLabel} mb-1">{title}</h3>
					<ul class="flex flex-col gap-1">
						{#each list as d (d.id)}
							<li>
								<button
									type="button"
									class="flex w-full items-baseline gap-3 rounded-md border border-border/50 bg-card px-3 py-2 text-left hover:border-border"
									onclick={() => onjump(d.path, d.startLine || d.line, d.line)}
									data-testid="finding"
								>
									<span class="shrink-0 font-mono text-[11px] text-muted-foreground">{where(d)}</span>
									<span class="min-w-0 flex-1">{d.body}</span>
									{#if !d.ai}<span class={caption}>edited</span>{/if}
								</button>
							</li>
						{/each}
					</ul>
				</section>
			{/if}
		{/each}
		{#if unplaced.length}
			<section aria-label="Not on a diff line">
				<h3 class="{fieldLabel} mb-1">Not on a diff line</h3>
				<p class="mb-1 {caption}">
					Whole-file and general findings, and lines outside the diff. {isLocal() ? 'Copy as Markdown includes them.' : 'A Forgejo review adds them to its text.'}
				</p>
				<ul class="flex flex-col gap-1">
					{#each unplaced as d (d.id)}
						<li class="rounded-md border border-border/50 bg-card px-3 py-2" data-testid="unplaced-finding">
							<span class="font-mono text-[11px] text-muted-foreground">{where(d)} · {d.severity.replace('_', ' ')}</span>
							<p>{d.body}</p>
							{#if d.reasoning}<p class="mt-1 {caption}">{d.reasoning}</p>{/if}
						</li>
					{/each}
				</ul>
			</section>
		{/if}
		{#if !findings.length}<p class={caption}>No findings. Drafts you deleted are gone from here too.</p>{/if}
	{/if}
</div>
