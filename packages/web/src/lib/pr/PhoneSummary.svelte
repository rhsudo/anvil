<!--
	A pull request's Summary on a phone: the description, what blocks the merge, the conversation in order with its code
	threads, then the people, each changed in a sheet. Its behaviour is summary.svelte.ts's and people.svelte.ts's.
-->
<script lang="ts">
	import { untrack } from 'svelte';
	import { Icon, PhoneRow, PhoneSheet, PhoneTextField, phone, toneText, type InspectorField } from '@anvil/design-system';
	import { fences } from '../diagrams/fences.ts';
	import { threadHunk, threadPlace, threadStatus } from '#lib/comments.svelte.ts';
	import Stats from '#lib/Stats.svelte';
	import type { ReviewThread, TimelineCommit, TimelineEntry } from '../../client/anvil/v1/pr_pb.ts';
	import type { PrView } from './state.svelte.ts';
	import { BIG_GROUP } from './summary.svelte.ts';
	import { ago, eventWords, full, short, statTones, verdicts } from './timeline.ts';

	let { view }: { view: PrView } = $props();

	const { summary: story, people, p } = $derived(view);
	const { data: summary, open, rows, events } = $derived(story);
	const { actions, readiness, picking, candidates } = $derived(people);
	$effect(() => people.follow());

	const FIELDS: { id: InspectorField; label: string; none: string }[] = [
		{ id: 'reviewers', label: 'Reviewers', none: 'None yet' },
		{ id: 'assignees', label: 'Assignees', none: 'No one' },
		{ id: 'labels', label: 'Labels', none: 'None' },
		{ id: 'milestone', label: 'Milestone', none: 'None' }
	];
	const values: Record<InspectorField, string> = $derived({
		reviewers: people.reviewers.map((r) => `${r.login} (${r.verdict.replace('-', ' ')})`).join(', '),
		assignees: actions?.assignees.join(', ') ?? '',
		labels: actions?.labels.map((l) => l.name).join(', ') ?? '',
		milestone: actions?.milestone?.title ?? ''
	});
	function change(field: InspectorField) {
		people.error = '';
		void people.pick(field);
	}
	const picked = $derived(FIELDS.find((f) => f.id === picking));

	let talk = $state<HTMLElement>();
	const keepPlace = (el: HTMLElement) => untrack(() => void (el.scrollTop = story.place));

	const quiet = 'text-[13px] text-muted-foreground';
	const alert = 'text-[14px] text-[var(--ds-danger)] [overflow-wrap:anywhere]';
	const prose = 'anvil-markdown [overflow-wrap:anywhere]';
	const choice = `${phone.row(true)} disabled:opacity-45`;
</script>

{#snippet when(at: string)}<time class="{quiet} whitespace-nowrap" datetime={at} title={full(at)}>{ago(at)}</time>{/snippet}

{#snippet words(who: string, what: string, at: string)}
	<p class="min-w-0 [overflow-wrap:anywhere]"><b class="font-[650]">{who}</b> {what} {@render when(at)}</p>
{/snippet}

{#snippet more(key: string, text: string)}
	<button type="button" class="{phone.btn('default', true)} self-start" aria-expanded={!!open[key]} onclick={() => (open[key] = !open[key])}>{text}</button>
{/snippet}

{#snippet html(body: string)}
	<!-- eslint-disable-next-line svelte/no-at-html-tags -- sanitized on the server (crates/core/src/markdown.rs) -->
	{#if body}<div {@attach fences} class={prose}>{@html body}</div>{/if}
{/snippet}

{#snippet commit(c: TimelineCommit)}
	<li class="flex items-baseline gap-2.5 py-1 text-[14px]"><span class="min-w-0 flex-1 [overflow-wrap:anywhere]">{c.subject}</span><code class="font-mono text-[12px] text-muted-foreground">{short(c.sha)}</code></li>
{/snippet}

{#snippet entry(e: TimelineEntry)}
	{@const v = e.entry}
	{#if v.case === 'description'}
		{@render words(v.value.author, 'opened this pull request', e.at)}
	{:else if v.case === 'item'}
		{@const it = v.value}
		{@const verdict = verdicts[it.verdict]}
		<div class="flex flex-wrap items-center gap-x-2.5 gap-y-1">
			{@render words(it.author, it.kind === 'review' ? (it.bodyHtml ? 'reviewed' : 'reviewed without a comment') : 'commented', e.at)}
			{#if verdict && it.verdict !== 'COMMENTED'}<span class={phone.tag(verdict.tone === 'success' ? 'ok' : verdict.tone)}>{verdict.label}</span>{/if}
		</div>
		{@render html(it.bodyHtml)}
		{#if it.url}
			<!-- eslint-disable-next-line svelte/no-navigation-without-resolve -- the comment on Forgejo, not an app route -->
			<a class="{quiet} inline-flex min-h-11 items-center self-start" href={it.url} target="_blank" rel="noreferrer">On Forgejo ↗</a>
		{/if}
	{:else if v.case === 'bots'}
		{@const b = v.value}
		{@render words(b.login, `commented ${b.items.length} times`, e.at)}
		{#if open[e.key]}{#each b.items as it, i (i)}{@render html(it.bodyHtml)}{/each}{:else}<p class="line-clamp-2 {quiet}">{b.summary}</p>{/if}
		{@render more(e.key, open[e.key] ? 'Hide' : 'Show')}
	{:else if v.case === 'commits'}
		{@const c = v.value}
		{@const big = c.commits.length > BIG_GROUP}
		{@render words(c.author || 'Someone', `pushed ${c.commits.length} ${c.commits.length === 1 ? 'commit' : 'commits'}`, e.at)}
		{#if big && !open[e.key]}
			<p class={quiet}>{c.summary}</p>
			<ul>{#each c.preview as one (one.sha)}{@render commit(one)}{/each}</ul>
		{:else}
			<ul>
				{#each c.lines as line, i (i)}
					{#if line.commit}{@render commit(line.commit)}{:else}<li class="py-1 {quiet}">{line.merges.length} {line.merges.length === 1 ? 'merge' : 'merges'} from {line.mergesFrom}</li>{/if}
				{/each}
			</ul>
		{/if}
		{#if big}{@render more(e.key, open[e.key] ? 'Show fewer' : `Show all ${c.commits.length}`)}{/if}
	{:else if v.case === 'event'}
		{@const ev = v.value}
		{@const what = ev.kind === 'force-push' ? ` ${short(ev.before)} → ${short(ev.after)}` : ev.kind === 'review-requested' ? ` ${ev.reviewer}` : ''}
		{@render words(ev.actor || 'Someone', `${eventWords[ev.kind] ?? ev.kind}${what}`, e.at)}
	{:else if v.case === 'events'}
		{@const g = v.value}
		{@render words(g.actor || 'Someone', g.kind === 'force-push' ? `force-pushed ${g.events.length} times` : `requested ${g.events.length} reviews`, e.at)}
		{#if g.kind === 'review-requested'}<p class={quiet}>{g.events.map((x) => x.reviewer).join(', ')}</p>{/if}
	{/if}
{/snippet}

{#snippet thread(t: ReviewThread, key: string)}
	{@const status = threadStatus(t)}
	{@const hunk = threadHunk(t)}
	{@render words(t.comments[0]?.author ?? '', 'commented on code', t.comments[0]?.createdAt ?? '')}
	<p class="{quiet} [overflow-wrap:anywhere]"><code class="font-mono">{threadPlace(t)}</code>{[t.outdated && 'Not on this diff', status].filter(Boolean).map((x) => ` · ${x}`).join('')}</p>
	{#if !status || open[key]}
		{#if hunk}<pre class="overflow-x-auto rounded-[var(--ds-radius)] bg-muted px-3 py-2 font-code text-[12px]">{hunk}</pre>{/if}
		{#each t.comments as c, i (c.id)}
			{#if i}{@render words(c.author, 'answered', c.createdAt)}{/if}
			{@render html(c.bodyHtml)}
		{/each}
	{/if}
	<div class="flex flex-wrap gap-2">
		{#if status}{@render more(key, open[key] ? 'Fold' : `Show ${t.comments.length} ${t.comments.length === 1 ? 'comment' : 'comments'}`)}{/if}
		<button type="button" class={phone.btn('default', true)} onclick={() => view.openThread(t)}>Open in Changes</button>
	</div>
{/snippet}

<div class="min-h-0 flex-1 overflow-y-auto pb-[max(env(safe-area-inset-bottom),24px)] font-sans text-[15px] leading-[1.5]" data-testid="summary" {@attach keepPlace} onscroll={(event) => (story.place = event.currentTarget.scrollTop)}>
	{#if story.error}
		<div class="flex flex-col gap-3 p-4">
			<p role="alert" class={alert}>{story.error}</p>
			<button type="button" class={phone.btn()} onclick={view.retry}>Retry</button>
		</div>
	{:else if !summary}
		<p class="p-4 text-muted-foreground" role="status">Loading summary…</p>
	{:else}
		<section class="flex flex-col gap-3 p-4" aria-label="Description">
			{@render words(summary.author, 'opened this pull request', summary.openedAt)}
			<div class="flex flex-wrap gap-2">
				<button type="button" class={phone.btn('default', true)} onclick={() => view.show('changes')}>
					{summary.files}
					{summary.files === 1 ? 'file' : 'files'} <span class="text-[color:var(--code-added)]">+{summary.additions}</span>
					<span class="text-[color:var(--code-deleted)]">−{summary.deletions}</span>
				</button>
				<button type="button" class={phone.btn('default', true)} onclick={() => view.show('commits')}>{summary.commits} {summary.commits === 1 ? 'commit' : 'commits'}</button>
				<button type="button" class={phone.btn('default', true)} onclick={() => talk?.scrollIntoView({ behavior: 'smooth', block: 'start' })}>Conversation · {events} ↓</button>
			</div>
			{#if summary.descriptionHtml}
				<!-- eslint-disable-next-line svelte/no-at-html-tags -- sanitized on the server (crates/core/src/markdown.rs) -->
				<div {@attach fences} class={prose} data-testid="description">{@html summary.descriptionHtml}</div>
			{:else}
				<p class="text-muted-foreground italic" data-testid="description">No description provided by @{summary.author}.</p>
			{/if}
		</section>
	{/if}

	<section class="px-4 pb-4" aria-label="Ready to merge?">
		<div class={phone.card()}>
			<h2 class={phone.heading}>Ready to merge?</h2>
			{#if readiness}
				<p class="font-[650] {toneText(readiness.tone)}" data-testid="readiness">{readiness.label}</p>
				{#if readiness.details.length}
					<ul class="mt-1 list-disc pl-4 text-[14px] text-muted-foreground">{#each readiness.details as detail (detail)}<li>{detail}</li>{/each}</ul>
				{/if}
				{#if actions?.autoMergeScheduled}<p class="mt-1 text-[14px] text-[var(--color-info)]">Merges when its checks succeed.</p>{/if}
			{:else if people.error}
				<p role="alert" class={alert}>{people.error}</p>
				<button type="button" class="{phone.btn()} mt-2 w-full" onclick={view.retry}>Retry</button>
			{:else}
				<p role="status" class="text-muted-foreground">Loading…</p>
			{/if}
		</div>
	</section>

	{#if summary}
		{#if summary.stats?.timeline.length}<div class="border-t border-border"><Stats phone stats={summary.stats} tones={statTones} words={story.statWords} /></div>{/if}
		<section class="border-t border-border" aria-label="Conversation">
			<div bind:this={talk} class={phone.caption}><h2 class={phone.heading}>Conversation</h2><span class={quiet}>{events} {events === 1 ? 'event' : 'events'}</span></div>
			<ol aria-label="Timeline">
				{#each rows as r (r.key)}
					<li class="border-b border-border px-4 {r.kind === 'day' ? 'py-1.5' : 'flex flex-col gap-2 py-3'}" data-entry={r.kind === 'entry' ? r.entry.entry.case : r.kind}>
						{#if r.kind === 'day'}<p class={phone.heading}>{r.label}</p>{:else if r.kind === 'thread'}{@render thread(r.thread, r.key)}{:else}{@render entry(r.entry)}{/if}
					</li>
				{/each}
			</ol>
		</section>
	{/if}

	{#if actions}
		<section aria-label="Details">
			<div class={phone.caption}><h2 class={phone.heading}>Details</h2></div>
			<!-- A change refused after its sheet was closed. -->
			{#if people.error && !picked}<p role="alert" class="{alert} px-4 pb-2">{people.error}</p>{/if}
			<div class={phone.fields}>
				{#each FIELDS as f (f.id)}
					{@const why = actions.editBlocked[f.id]}
					<div data-testid={f.id}>
						<PhoneRow title={f.label} sub={[values[f.id] || f.none, why].filter(Boolean).join(' · ')} onclick={why ? undefined : () => change(f.id)}>
							{#snippet right()}{#if !why}<Icon name="chevron-right" size={18} class="mt-1 text-muted-foreground" />{/if}{/snippet}
						</PhoneRow>
					</div>
				{/each}
			</div>
			{#if p?.url.startsWith('http')}
				<!-- eslint-disable-next-line svelte/no-navigation-without-resolve -- the PR on Forgejo -->
				<a class={phone.row(true)} href={p.url} target="_blank" rel="noreferrer"><Icon name="external" size={22} class="text-muted-foreground" /><span class="{phone.rowText} {phone.rowTitle}">Open in Forgejo</span></a>
			{/if}
		</section>
	{/if}
</div>

<!-- A choice shows what the server has: it changes once the forge has taken it. -->
{#snippet option(role: 'checkbox' | 'radio', text: string, on: boolean, pick: () => unknown, color = '')}
	<button type="button" {role} aria-checked={on} class={choice} disabled={!!people.busy} onclick={() => void pick()}>
		{#if color}<span class="size-3 flex-none rounded-full" style:background="#{color}"></span>{/if}
		<span class="{phone.rowText} {phone.rowTitle}">{text}</span>
		{#if on}<Icon name="check" size={20} />{/if}
	</button>
{/snippet}

<PhoneSheet title={picked?.label ?? 'Details'} flush bind:open={() => !!picked, (shown: boolean) => { if (!shown && people.picking) void people.pick(''); }}>
	{#if picked}
		{#if people.error}<p role="alert" class="{alert} px-4 pb-2">{people.error}</p>{/if}
		{#if !candidates}
			<p class="px-4 {people.candidatesError ? alert : 'text-muted-foreground'}" role={people.candidatesError ? 'alert' : 'status'}>{people.candidatesError || 'Loading…'}</p>
		{:else if picked.id === 'milestone'}
			<div class={phone.fields} role="radiogroup" aria-label="Milestone">
				{#each people.milestones as m (m.value)}{@render option('radio', m.label, m.value === String(actions?.milestone?.id ?? 0n), () => people.setMilestone(m.value))}{/each}
			</div>
		{:else}
			<PhoneTextField label="Find {picked.label.toLowerCase()}" type="search" autocomplete="off" bind:value={people.filter} />
			<div role="group" aria-label={picked.label}>
				{#each people.choices as c (c.id)}{@render option('checkbox', c.text, c.on, () => people.toggle(c), c.color)}{:else}<p class="px-4 py-3 text-muted-foreground">Nothing to choose.</p>{/each}
			</div>
		{/if}
	{/if}
</PhoneSheet>
