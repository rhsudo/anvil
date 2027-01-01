<!--
	The AI review on a phone: its setup, pi's run, then its verdict and its findings by severity, each opening at its line in
	the diff. Its behaviour is state.svelte.ts's.
-->
<script lang="ts">
	import { untrack } from 'svelte';
	import { resolve } from '$app/paths';
	import { PhoneSelect, PhoneSheet, phone, press, toneText, type Tone } from '@anvil/design-system';
	import ChatView from '#lib/ChatView.svelte';
	import { isLocal } from '#lib/comments.svelte.ts';
	import type { Tabbed } from '#lib/pr/tabs.svelte.ts';
	import type { ReviewDraft } from '../../client/anvil/v1/pr_pb.ts';
	import { lines, placed, PROMPTS, SEVERITIES, split } from './state.svelte.ts';

	let { view }: { view: Tabbed } = $props();

	const review = $derived(view.aiReview);
	const { now, setup, options, running, result, chosen, levels, findings, unplaced } = $derived(review);
	const bySeverity = $derived(SEVERITIES.map((s) => ({ ...s, of: findings.filter((d) => d.severity === s.id) })).filter((s) => s.of.length));
	const tones: Record<string, Tone> = { important: 'danger', nit: 'warn', pre_existing: 'muted' };

	/** The setup over a written review (Run again). */
	let again = $state(false);
	const keepPlace = (el: HTMLElement) => untrack(() => void (el.scrollTop = review.place));
	const quiet = 'text-[14px] text-muted-foreground [overflow-wrap:anywhere]';
	const alert = 'text-[14px] text-[var(--ds-danger)] [overflow-wrap:anywhere]';
	const fold = 'flex min-h-11 cursor-pointer items-center';
	/** pi's run is drawn as on the desktop: what is tapped in it grows to a thumb's size. */
	const thumbs = '[&_button]:min-h-11 [&_button]:min-w-11 [&_summary]:py-3.5';
</script>

<!-- Backticked spans as code; the rest as text. -->
{#snippet prose(text: string)}{#each text.split('`') as t, k (k)}{#if k % 2}<code class="font-mono text-[13px]">{t}</code>{:else}{t}{/if}{/each}{/snippet}

{#snippet finding(d: ReviewDraft)}
	{@const { problem, fix } = split(d.body)}
	{@const opens = placed(d)}
	<svelte:element
		this={opens ? 'button' : 'div'}
		type={opens ? 'button' : undefined}
		role={opens ? undefined : 'group'}
		class="{phone.card()} flex w-full flex-col gap-2 text-left [button&]:active:bg-muted"
		onclick={opens ? () => view.findingAt(d.path, d.startLine || d.line, d.line) : undefined}
		data-testid={opens ? 'finding' : 'unplaced-finding'}
	>
		<span class={quiet}
			>{#if d.path}<code class="font-mono">{d.path}</code> {lines(d)}{:else}General{/if}{opens ? '' : ' · Not on the diff'}{d.ai ? '' : ' · Edited'}</span
		>
		<span class="[overflow-wrap:anywhere]">{@render prose(problem)}</span>
		{#if fix}<span class="[overflow-wrap:anywhere]"><b class="font-[550]">Fix:</b> {@render prose(fix)}</span>{/if}
		{#if d.reasoning}<span class={quiet}>{@render prose(d.reasoning)}</span>{/if}
	</svelte:element>
{/snippet}

{#snippet form()}
	{#if review.setupError}
		<div class="flex flex-col gap-3 p-4">
			<p role="alert" class={alert}>{review.setupError}</p>
			<button type="button" class={phone.btn()} onclick={review.retry}>Retry</button>
		</div>
	{:else if !setup}<p class="p-4 text-muted-foreground" role="status">Reading the review…</p>
	{:else if setup.unavailable}
		<div class="flex flex-col gap-3 p-4">
			<p role="status">AI reviews are off: no model is set up. <span class={quiet}>{setup.unavailable}</span></p>
			<a class={phone.btn()} href="{resolve('/settings')}?section=ai">Set up in Settings</a>
		</div>
	{:else if options}
		<form
			aria-label="AI review setup"
			onsubmit={press(() => {
				again = false;
				return review.run();
			})}
		>
			<div class={phone.fields}>
				<PhoneSelect label="Model" bind:value={options.model} options={review.models} />
				<PhoneSelect label="Thinking" bind:value={options.thinking} disabled={!levels.length} options={levels.map((l) => ({ value: l, label: l }))} />
				<PhoneSelect label="Prompt" bind:value={options.prompt} options={PROMPTS} />
			</div>
			<div class="flex flex-col gap-3 p-4">
				{#if setup.diffOnly}<p class="text-[var(--ds-warning)]" role="status">{setup.diffOnly}</p>{/if}
				<p class={quiet}>pi reads the checkout with every tool but edit and write, Bash included. Its findings become your comments, not sent until you finish the review.</p>
				<button type="submit" class={phone.btn('primary')} disabled={!chosen}>{result ? 'Run again' : 'Run review'}</button>
			</div>
		</form>
	{/if}
{/snippet}

{#if running}
	<div class="flex min-h-0 flex-1 flex-col gap-3 p-4 font-sans text-[15px]" data-testid="ai-review">
		<div class="flex items-center gap-3">
			<p class="min-w-0 flex-1" role="status">
				{#if running.waiting}Waiting for the model ({running.model})…{:else}Reviewing with {running.model}… <span class="font-mono tabular-nums">{review.elapsed}</span>{/if}
			</p>
			<button type="button" class={phone.btn('default', true)} onclick={press(review.cancel)}>Cancel</button>
		</div>
		{#if review.actionError}<p role="alert" class={alert}>{review.actionError}</p>{/if}
		{#if review.error}<p role="alert" class={alert}>{review.error}</p><button type="button" class={phone.btn()} onclick={review.retry}>Retry</button>{/if}
		{#if running.chatId}<div class="flex min-h-0 flex-1 flex-col {thumbs}">{#key [running.chatId, review.tries].join()}<ChatView chatId={running.chatId} readonly />{/key}</div>{/if}
	</div>
{:else}
	<div class="min-h-0 flex-1 overflow-y-auto pb-6 font-sans text-[15px] leading-[1.5]" data-testid="ai-review" {@attach keepPlace} onscroll={(event) => (review.place = event.currentTarget.scrollTop)}>
		{#if review.error || review.actionError || now?.state.case === 'failed'}
			<div class="flex flex-col gap-3 border-b border-border p-4">
				{#if review.error}
					<p role="alert" class={alert}>{review.error}</p>
					<button type="button" class={phone.btn()} onclick={review.retry}>Retry</button>
				{/if}
				{#if review.actionError}<p role="alert" class={alert}>{review.actionError}</p>{/if}
				{#if now?.state.case === 'failed'}
					{@const f = now.state.value}
					<p role="alert" class={alert}>The review did not finish. {f.message}</p>
					{#if f.chatId}
						<details class={quiet}>
							<summary class={fold}>What pi did</summary>
							<div class="flex h-[60vh] flex-col {thumbs}"><ChatView chatId={f.chatId} model={f.model} readonly /></div>
						</details>
					{/if}
					{#if f.answer}
						<details class={quiet}>
							<summary class={fold}>What pi answered</summary>
							<pre class="font-code text-[13px] whitespace-pre-wrap [overflow-wrap:anywhere]">{f.answer}</pre>
						</details>
					{/if}
				{/if}
			</div>
		{/if}
		{#if result}
			<div class="flex flex-col gap-2 border-b border-border p-4">
				<h2 class="text-[19px] leading-[1.3] font-[650] {toneText(result.correctness === 'Correct' ? 'ok' : 'danger')}" data-testid="verdict">{result.correctness}</h2>
				<p class={quiet}>Confidence {Math.round(result.confidence * 100)}%</p>
				{#if result.explanation}<p class="[overflow-wrap:anywhere]">{result.explanation}</p>{/if}
				<p class={quiet}>{result.model} · {result.prompt} · {review.written}</p>
				{#if result.stale}<p role="status" class="text-[14px] text-[var(--ds-warning)]">Written before the latest changes: run again.</p>{/if}
				<div class={phone.btns}>
					<button type="button" class={phone.btn()} onclick={press(review.copy)}>Copy as Markdown</button>
					<button type="button" class={phone.btn()} aria-haspopup="dialog" onclick={() => (again = true)}>Run again</button>
				</div>
				{#if review.copied}<p role="status" class={quiet}>{review.copied}</p>{/if}
			</div>
			{#each bySeverity as s (s.id)}
				<section aria-label={s.label}>
					<div class={phone.caption}><h3 class="{phone.heading} flex items-center gap-2"><span class="{phone.dot(true)} {toneText(tones[s.id])}"></span>{s.label} {s.of.length}</h3></div>
					<ul class="flex flex-col gap-2.5 px-4">{#each s.of as d (d.id)}<li>{@render finding(d)}</li>{/each}</ul>
				</section>
			{:else}
				<p class="p-4 {quiet}">No findings. Those you deleted are gone from here too.</p>
			{/each}
			{#if unplaced.length}
				<p class="px-4 pt-4 {quiet}">“Not on the diff”: whole-file and general findings, and lines outside the diff. {isLocal() ? 'Copy as Markdown includes them.' : 'The review adds them to its text.'}</p>
			{/if}
		{:else}
			{@render form()}
		{/if}
	</div>
	{#if result}<PhoneSheet title="Run the review again" flush bind:open={again}>{@render form()}</PhoneSheet>{/if}
{/if}
