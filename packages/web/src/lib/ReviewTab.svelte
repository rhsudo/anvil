<!--
	The Review tab on a computer: an AI review's setup, its run, its verdict, and its findings by severity. Its behaviour is
	ai-review/state.svelte.ts's.
-->
<script lang="ts">
	import ChatView from '#lib/ChatView.svelte';
	import AdapterHint from '#lib/AdapterHint.svelte';
	import { lines, placed, PROMPTS, split, type AiReview } from '#lib/ai-review/state.svelte.ts';
	import { comments, isLocal } from '#lib/comments.svelte.ts';
	import { btn, fieldLabel, press, SelectField } from '@anvil/design-system';
	import type { ReviewDraft } from '../client/anvil/v1/pr_pb.ts';

	let {
		review,
		onjump
	}: {
		review: AiReview;
		/** Opens Changes at a finding's lines. */
		onjump: (path: string, start: number, end: number) => void;
	} = $props();

	const { now: rs, setup, options, running, result, chosen, levels, findings, unplaced, copied } = $derived(review);
	const caption = 'text-[length:var(--type-caption)] text-muted-foreground';
	/** Each severity's dot, as plannotator marks its findings. */
	const DOT: Record<string, string> = { important: 'bg-[var(--ds-danger)]', nit: 'bg-[var(--ds-warning)]', pre_existing: 'bg-muted-foreground' };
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
	{#if review.error}<p role="alert" class="text-[var(--ds-danger)]">{review.error}</p>{/if}
	{#if review.setupError}<p role="alert" class="text-[var(--ds-danger)]">{review.setupError}</p>{/if}
	{#if setup?.unavailable}<AdapterHint text="AI reviews are off: no model is set up." section="ai" caption={setup.unavailable} />{/if}

	{#if running}
		<!-- The run takes the tab's whole height, as the guide's does while it writes. -->
		<div class="flex min-h-0 flex-1 flex-col gap-3 rounded-lg border border-border/50 bg-card px-4 py-3">
			<div class="flex items-center gap-3" role="status">
				{#if running.waiting}<span>Waiting for the model ({running.model})…</span>{:else}<span>Reviewing with {running.model}… <span class="font-mono tabular-nums">{review.elapsed}</span></span>{/if}
				<button type="button" class="{btn()} ml-auto" onclick={press(review.cancel)}>Cancel</button>
			</div>
			<!-- pi's run as a chat: its thinking, each command and what it returned, its answer. Read only: Cancel stops it. -->
			{#if running.chatId}<div class="flex min-h-0 flex-1 flex-col">{#key running.chatId}<ChatView chatId={running.chatId} readonly />{/key}</div>{/if}
		</div>
	{:else if options && setup && !setup.unavailable}
		<form
			class="flex flex-wrap items-end gap-3 rounded-md border bg-card p-4"
			aria-label="AI review setup"
			onsubmit={press(() => review.run())}
		>
			<div class="min-w-56">
				<SelectField label="Model" bind:value={options.model} options={review.models} />
			</div>
			<div class="w-32"><SelectField label="Thinking" bind:value={options.thinking} disabled={!levels.length} options={levels.map((l) => ({ value: l, label: l }))} /></div>
			<div class="w-64">
				<SelectField
					label="Prompt"
					bind:value={options.prompt}
					options={PROMPTS}
				/>
			</div>
			<button type="submit" class={btn('primary')} disabled={!chosen}>{result ? 'Run again' : 'Run review'}</button>
			{#if setup.diffOnly}<p class="w-full text-[var(--ds-warning)]" role="status">{setup.diffOnly}</p>{/if}
			<p class="w-full {caption}">pi reads the checkout with every tool but edit and write, Bash included. Its findings become your drafts.</p>
		</form>
	{:else if !setup && !review.setupError}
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
	{#if review.actionError}<p role="alert" class="text-[var(--ds-danger)]">{review.actionError}</p>{/if}

	<!-- While a run fills the tab, the last result waits under it: it comes back when the run ends or is cancelled. -->
	{#if result && !running}
		{@const ok = result.correctness === 'Correct'}
		<div class="flex flex-col gap-3 [&_code]:[box-decoration-break:clone]">
			<div class="rounded px-4 py-3 {ok ? 'bg-[var(--ds-success)]/5' : 'bg-[var(--ds-danger)]/5'}">
				<div class="flex flex-wrap items-baseline gap-2">
					<span class="text-[12.5px] font-semibold {ok ? 'text-[var(--ds-success)]' : 'text-[var(--ds-danger)]'}" data-testid="verdict">{result.correctness}</span>
					<span class="text-[12px] text-muted-foreground">Confidence {Math.round(result.confidence * 100)}%</span>
					{#if copied}<span class="ml-auto {caption}" role="status">{copied}</span>{/if}
					<button type="button" class="{btn()} {copied ? '' : 'ml-auto'}" onclick={press(review.copy)}>Copy as Markdown</button>
				</div>
				{#if result.explanation}<p class="mt-1.5 text-[12.5px] leading-relaxed text-foreground/80">{result.explanation}</p>{/if}
				<p class="mt-2 font-mono text-[11px] text-muted-foreground/70">
					{result.model} · {result.prompt} · {review.written}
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
						“Not on the diff”: whole-file and general findings, and lines outside the diff. {isLocal() ? 'Copy as Markdown includes them.' : `${comments.ref?.local ? 'Your' : 'A Forgejo'} review adds them to its text.`}
					</p>
				{/if}
				<ul class="flex flex-col gap-2">
					{#each findings as d (d.id)}<li>{@render card(d, placed(d))}</li>{/each}
				</ul>
			{/if}
		</div>
		{#if !findings.length}<p class={caption}>No findings. Drafts you deleted are gone from here too.</p>{/if}
	{/if}
</div>
