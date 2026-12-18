<script lang="ts">
	import { fences } from './diagrams/fences.ts';
	// The donor's Summary tab (components/PrFeedbackView.tsx): the PR's description, then one timeline of pushes,
	// reviews, comments and events, oldest first, on a rail (components/ui/timeline.tsx). Code threads (G10) take their
	// place by their first comment's time, with Reply and Resolve (local) as in the diff; unread marks, filters and keys
	// are not ported.
	import { ConnectError } from '@connectrpc/connect';
	import { pr } from '#lib/api.ts';
	import { btn, type Tone } from '@anvil/design-system';
	import ThreadView from '#lib/ThreadView.svelte';
	import Stats from '#lib/Stats.svelte';
	import { stateWord } from '#lib/duration.ts';
	import { comments } from '#lib/comments.svelte.ts';
	import type { ReviewThread } from '../client/anvil/v1/pr_pb.ts';
	import type { GetSummaryResponse, TimelineCommit, TimelineEntry, TimelineItem } from '../client/anvil/v1/pr_pb.ts';

	let {
		prRef,
		updatedAt,
		onchanges,
		onthread
	}: {
		prRef: { owner: string; repo: string; index: number };
		/** The PR's update time: a change (a new comment, a push) reads the summary again. */
		updatedAt: string;
		onchanges: () => void;
		/** Opens a code thread where it is in Changes. */
		onthread: (t: ReviewThread) => void;
	} = $props();

	let summary = $state<GetSummaryResponse>();
	/** A PR's states' tones for its Stats. */
	const statTones: Record<string, Tone> = { open: 'open', 'in review': 'review', 'changes requested': 'warn', approved: 'info', merged: 'merged', closed: 'muted' };
	const statWords = $derived(Object.fromEntries((summary?.stats?.totals ?? []).map((t) => [t.state, stateWord(t.state)])));
	let error = $state('');

	$effect(() => {
		const ref = prRef;
		void updatedAt;
		let current = true;
		error = '';
		pr.getSummary({ pr: ref })
			.then((s) => current && (summary = s))
			.catch((e) => current && (error = ConnectError.from(e).rawMessage));
		return () => (current = false);
	});

	/** The donor's BIG_GROUP: a longer push or bot run shows a summary and a preview until Show all. */
	const BIG_GROUP = 8;
	let open = $state<Record<string, boolean>>({});

	const relative = new Intl.RelativeTimeFormat(undefined, { numeric: 'auto' });
	function ago(at: string): string {
		const seconds = (Date.parse(at) - Date.now()) / 1000;
		const steps: [Intl.RelativeTimeFormatUnit, number][] = [
			['year', 31536000],
			['month', 2592000],
			['week', 604800],
			['day', 86400],
			['hour', 3600],
			['minute', 60]
		];
		for (const [unit, size] of steps) if (Math.abs(seconds) >= size) return relative.format(Math.round(seconds / size), unit);
		return 'just now';
	}
	const day = (at: string) => new Date(at).toLocaleDateString(undefined, { weekday: 'long', month: 'long', day: 'numeric', year: 'numeric' });
	const full = (at: string) => new Date(at).toLocaleString();
	const short = (sha: string) => sha.slice(0, 7);

	/** Entries with a day line before the first entry of each day, as the donor's rail parts days. */
	const rows = $derived.by(() => {
		type Row = { kind: 'day'; key: string; label: string } | { kind: 'entry'; entry: TimelineEntry } | { kind: 'thread'; thread: ReviewThread };
		const out: Row[] = [];
		const timed: { at: string; row: Row }[] = [
			...(summary?.entries ?? []).map((entry) => ({ at: entry.at, row: { kind: 'entry' as const, entry } })),
			...(comments.data?.threads ?? []).map((thread) => ({ at: thread.comments[0]?.createdAt ?? '', row: { kind: 'thread' as const, thread } }))
		];
		// Stable: a thread posted with its review comes after it.
		timed.sort((a, b) => Date.parse(a.at) - Date.parse(b.at));
		let last = '';
		for (const { at, row } of timed) {
			const label = day(at);
			if (label !== last) out.push({ kind: 'day', key: `day:${label}`, label });
			last = label;
			out.push(row);
		}
		return out;
	});

	const verdicts: Record<string, { label: string; tone: string }> = {
		APPROVED: { label: 'Approved', tone: 'success' },
		CHANGES_REQUESTED: { label: 'Changes requested', tone: 'danger' },
		COMMENTED: { label: 'Reviewed', tone: 'muted' },
		DISMISSED: { label: 'Dismissed', tone: 'muted' }
	};
	const toneText: Record<string, string> = {
		success: 'text-[color:var(--color-success)] border-[color:var(--color-success)]/40 bg-[color:var(--color-success)]/10',
		danger: 'text-[color:var(--color-danger)] border-[color:var(--color-danger)]/40 bg-[color:var(--color-danger)]/10',
		warning: 'text-[color:var(--color-warning)] border-[color:var(--color-warning)]/40 bg-[color:var(--color-warning)]/10',
		info: 'text-[color:var(--color-info)] border-[color:var(--color-info)]/40 bg-[color:var(--color-info)]/10',
		muted: 'text-muted-foreground border-border bg-muted'
	};
	const node = 'absolute left-1 top-1 z-[1] grid size-6 place-items-center rounded-full border text-[10px] font-semibold shadow-[0_0_0_3px_var(--background)]';
	const title = 'text-[length:var(--type-body)] leading-snug';
	const meta = 'text-[length:var(--type-caption)] text-muted-foreground tabular-nums whitespace-nowrap';
	const eventWords: Record<string, string> = {
		'force-push': 'force-pushed',
		'review-requested': 'requested a review from',
		merged: 'merged this pull request',
		closed: 'closed this pull request',
		reopened: 'reopened this pull request'
	};
	const eventTone: Record<string, string> = { merged: 'info', closed: 'danger', reopened: 'success' };
	let timeline = $state<HTMLElement>();
	/** The timeline's entries and code threads, not its day headings. */
	const events = $derived(rows.filter((r) => r.kind !== 'day').length);
</script>

{#snippet when(at: string)}
	<time class={meta} datetime={at} title={full(at)}>{ago(at)}</time>
{/snippet}

{#snippet badge(text: string, tone: string)}
	<span class="inline-flex h-5 items-center rounded-full border px-2 text-[length:var(--type-caption)] font-medium {toneText[tone] ?? toneText.muted}">{text}</span>
{/snippet}

{#snippet body(item: TimelineItem)}
	{#if item.bodyHtml}
		<div class="mt-2 rounded-md border bg-background px-4 py-3">
			<!-- eslint-disable-next-line svelte/no-at-html-tags -- sanitized on the server (crates/core/src/markdown.rs) -->
			<div {@attach fences} class="anvil-markdown">{@html item.bodyHtml}</div>
		</div>
	{/if}
{/snippet}

{#snippet commitList(commits: TimelineCommit[])}
	<ul class="mt-1 flex max-w-[960px] flex-col">
		{#each commits as c (c.sha)}
			<li class="flex min-h-7 items-center gap-2.5 text-[length:var(--type-control)]">
				<span class="min-w-0 truncate">{c.subject}</span>
				<code class="font-mono text-[length:var(--type-code)] text-muted-foreground">{short(c.sha)}</code>
			</li>
		{/each}
	</ul>
{/snippet}

{#snippet row(e: TimelineEntry)}
	{@const v = e.entry}
	{#if v.case === 'description'}
		<span class="{node} border-border bg-background text-muted-foreground" role="img" aria-label="Opened">●</span>
		<p class="{title} text-muted-foreground"><b class="font-semibold text-foreground">{v.value.author}</b> opened this pull request {@render when(e.at)}</p>
	{:else if v.case === 'item'}
		{@const it = v.value}
		{@const verdict = verdicts[it.verdict]}
		<span
			class="{node} {toneText[verdict?.tone ?? 'muted']}"
			role="img"
			aria-label={it.kind === 'review' ? (verdict?.label ?? 'Review') : 'Comment'}>{it.kind === 'review' ? '✓' : '💬'}</span
		>
		<div class="flex min-h-8 flex-wrap items-center gap-x-2.5 gap-y-1">
			<p class={title}>
				<b class="font-semibold">{it.author}</b>
				{it.kind === 'review' ? (it.bodyHtml ? 'reviewed' : 'reviewed without a comment') : 'commented'}
			</p>
			{#if verdict && it.verdict !== 'COMMENTED'}{@render badge(verdict.label, verdict.tone)}{/if}
			{@render when(e.at)}
			<!-- eslint-disable-next-line svelte/no-navigation-without-resolve -- the comment on Forgejo, not an app route -->
			{#if it.url}<a class="ml-auto {meta} hover:text-foreground hover:underline" href={it.url} target="_blank" rel="noreferrer">On Forgejo ↗</a>{/if}
		</div>
		{@render body(it)}
	{:else if v.case === 'bots'}
		{@const b = v.value}
		<span class="{node} border-border bg-background text-muted-foreground" role="img" aria-label="Automation">⚙</span>
		<div class="flex min-h-8 flex-wrap items-center gap-x-2.5">
			<p class="{title} text-muted-foreground"><b class="font-semibold text-foreground">{b.login}</b> commented {b.items.length} times</p>
			{@render when(e.at)}
			<button type="button" class={btn('ghost')} aria-expanded={!!open[e.key]} onclick={() => (open[e.key] = !open[e.key])}
				>{open[e.key] ? 'Hide' : 'Show'}</button
			>
		</div>
		{#if open[e.key]}
			{#each b.items as it, i (i)}{@render body(it)}{/each}
		{:else}
			<p class="mt-1 truncate text-[length:var(--type-control)] text-muted-foreground">{b.summary}</p>
		{/if}
	{:else if v.case === 'commits'}
		{@const c = v.value}
		{@const big = c.commits.length > BIG_GROUP}
		<span class="{node} border-border bg-background text-muted-foreground" role="img" aria-label="Commits">⬆</span>
		<div class="flex min-h-8 flex-wrap items-center gap-x-2.5">
			<p class="{title} text-muted-foreground">
				<b class="font-semibold text-foreground">{c.author || 'Someone'}</b> pushed {c.commits.length}
				{c.commits.length === 1 ? 'commit' : 'commits'}
			</p>
			{@render when(e.at)}
		</div>
		{#if big && !open[e.key]}
			<p class="mt-1 text-[length:var(--type-control)] text-muted-foreground">{c.summary}</p>
			{@render commitList(c.preview)}
			<button type="button" class="{btn('ghost')} mt-1" onclick={() => (open[e.key] = true)}>Show all {c.commits.length}</button>
		{:else}
			<ul class="mt-1 flex max-w-[960px] flex-col">
				{#each c.lines as line, i (i)}
					{#if line.commit}
						<li class="flex min-h-7 items-center gap-2.5 text-[length:var(--type-control)]">
							<span class="min-w-0 truncate">{line.commit.subject}</span>
							<code class="font-mono text-[length:var(--type-code)] text-muted-foreground">{short(line.commit.sha)}</code>
						</li>
					{:else}
						<li class="flex min-h-7 items-center text-[length:var(--type-control)] text-muted-foreground">
							{line.merges.length}
							{line.merges.length === 1 ? 'merge' : 'merges'} from {line.mergesFrom}
						</li>
					{/if}
				{/each}
			</ul>
		{/if}
	{:else if v.case === 'event'}
		{@const ev = v.value}
		<span class="{node} {toneText[eventTone[ev.kind] ?? 'muted']}" role="img" aria-label={ev.kind}>•</span>
		<div class="flex min-h-8 flex-wrap items-center gap-x-2.5">
			<p class="{title} text-muted-foreground">
				<b class="font-semibold text-foreground">{ev.actor || 'Someone'}</b>
				{eventWords[ev.kind] ?? ev.kind}
				{#if ev.kind === 'force-push'}
					<code class="rounded bg-muted px-1 font-mono text-[length:var(--type-code)]">{short(ev.before)}</code> →
					<code class="rounded bg-muted px-1 font-mono text-[length:var(--type-code)]">{short(ev.after)}</code>
				{:else if ev.kind === 'review-requested'}
					<b class="font-semibold text-foreground">{ev.reviewer}</b>
				{/if}
			</p>
			{@render when(e.at)}
		</div>
	{:else if v.case === 'events'}
		{@const g = v.value}
		<span class="{node} border-border bg-background text-muted-foreground" role="img" aria-label={g.kind}>•</span>
		<div class="flex min-h-8 flex-wrap items-center gap-x-2.5">
			<p class="{title} text-muted-foreground">
				<b class="font-semibold text-foreground">{g.actor || 'Someone'}</b>
				{g.kind === 'force-push' ? `force-pushed ${g.events.length} times` : `requested ${g.events.length} reviews`}
			</p>
			{@render when(e.at)}
		</div>
		{#if g.kind === 'review-requested'}
			<p class="mt-1 text-[length:var(--type-control)] text-muted-foreground">{g.events.map((x) => x.reviewer).join(', ')}</p>
		{/if}
	{/if}
{/snippet}

{#if error}
	<p class="rounded-md border border-[var(--ds-danger-border)] bg-[var(--ds-danger-bg)] px-3 py-2 text-[var(--ds-danger)]" role="alert">{error}</p>
{:else if !summary}
	<p class="text-muted-foreground" role="status">Loading summary…</p>
{:else}
	<div class="min-h-0 flex-1 overflow-y-auto pb-8" data-testid="summary">
		<section class="mb-8 max-w-[960px]" aria-label="Description">
			<div class="mb-3 flex flex-wrap items-center gap-x-3 gap-y-1 text-[length:var(--type-control)] text-muted-foreground">
				<span><b class="font-semibold text-foreground">{summary.author}</b> opened this pull request</span>
				{@render when(summary.openedAt)}
				<button type="button" class={btn('ghost')} onclick={onchanges}>
					{summary.files}
					{summary.files === 1 ? 'file' : 'files'}
					<span class="text-[color:var(--code-added)]">+{summary.additions}</span>
					<span class="text-[color:var(--code-deleted)]">−{summary.deletions}</span>
				</button>
				<span>{summary.commits} {summary.commits === 1 ? 'commit' : 'commits'}</span>
				<!-- The timeline sits under a long description; this says it is there and takes you to it. -->
				<button type="button" class={btn('ghost')} onclick={() => timeline?.scrollIntoView({ behavior: 'smooth', block: 'start' })}>
					Timeline · {events}
					{events === 1 ? 'event' : 'events'} ↓
				</button>
			</div>
			{#if summary.descriptionHtml}
				<!-- eslint-disable-next-line svelte/no-at-html-tags -- sanitized on the server (crates/core/src/markdown.rs) -->
				<div {@attach fences} class="anvil-markdown" data-testid="description">{@html summary.descriptionHtml}</div>
			{:else}
				<p class="text-muted-foreground italic" data-testid="description">No description provided by @{summary.author}.</p>
			{/if}
		</section>

		{#if summary.stats?.timeline.length}
			<div class="mb-6 max-w-[960px] rounded-md border border-border"><Stats stats={summary.stats} tones={statTones} words={statWords} /></div>
		{/if}
		<div bind:this={timeline} class="mb-4 flex h-11 max-w-[960px] scroll-mt-2 items-center gap-3 rounded-md border border-border bg-[color-mix(in_oklab,var(--card)_85%,var(--muted))] px-4">
			<h2 class="m-0 text-[length:var(--type-section-title)] font-semibold">Timeline</h2>
			<span class="text-[length:var(--type-control)] text-muted-foreground">{events} {events === 1 ? 'event' : 'events'}</span>
		</div>
		<ol class="max-w-[960px]" aria-label="Timeline">
			{#each rows as r, i (r.kind === 'day' ? r.key : r.kind === 'thread' ? `thread:${r.thread.id}` : r.entry.key)}
				<li class="relative pb-6 pl-10" data-entry={r.kind === 'day' ? 'day' : r.kind === 'thread' ? 'thread' : r.entry.entry.case}>
					{#if i < rows.length - 1}<span class="absolute top-4 bottom-0 left-[15px] w-0.5 bg-border" aria-hidden="true"></span>{/if}
					{#if r.kind === 'day'}
						<span class="{node} border-border bg-background" aria-hidden="true"></span>
						<p class="flex min-h-8 items-center text-[length:var(--type-body)] font-semibold">{r.label}</p>
					{:else if r.kind === 'thread'}
						{@const t = r.thread}
						<span class="{node} {toneText.muted}" role="img" aria-label="Code comment">‹›</span>
						<div class="flex min-h-8 flex-wrap items-center gap-x-2.5">
							<p class={title}><b class="font-semibold">{t.comments[0]?.author}</b> commented on code</p>
							{@render when(t.comments[0]?.createdAt ?? '')}
						</div>
						<div class="mt-2"><ThreadView thread={t} onopen={() => onthread(t)} /></div>
					{:else}
						{@render row(r.entry)}
					{/if}
				</li>
			{/each}
		</ol>
	</div>
{/if}
