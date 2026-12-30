<!--
	The issue an agent proposed, waiting for your decision (goals/new-issue): select text to comment on it, add an
	overall comment, then Approve, Approve with feedback or Deny with feedback. Your decision and the feedback are the
	agent's `propose_issue` answer. A narrow port of Plannotator's annotate view (packages/ui: Viewer, CommentPopover,
	AnnotationPanel; MIT License, Copyright (c) Plannotator contributors): see docs/parity.md for what was left out.
	A goal's plan (goals/group-sessions, `kind` plan) is reviewed the same way, with its parsed groups and steps below.
-->
<script lang="ts">
	import { btn, Icon, press, SegmentedControl, toneText } from '@anvil/design-system';
	import type { Proposal } from '../../client/anvil/v1/issue_pb.ts';
	import type { Annotation } from '../annotations.ts';
	import { TALK_HINT } from '../board.ts';
	import Challenges from '../Challenges.svelte';
	import { fences } from '../diagrams/fences.ts';
	import Editor from '../Editor.svelte';
	import { PRS } from '../goalPrs.ts';
	import NoteField from '../NoteField.svelte';
	import { highlight, quoteOf, rangeOf, type Quote } from './quote.ts';
	import { Review } from './review.svelte.ts';

	let { proposal, onapproved }: { proposal: Proposal; onapproved?: (issueId: string) => void } = $props();

	// One per proposal: SessionPanels draws a newer one anew.
	// svelte-ignore state_referenced_locally
	const form = new Review(proposal, onapproved);
	const { draft, noun, groups, council } = form;

	let pick = $state<{ quote: Quote; top: number } | null>(null);
	let body = $state<HTMLDivElement>();
	let panel = $state<HTMLDivElement>();

	function selected() {
		const sel = getSelection();
		if (!body || !panel || !sel || sel.isCollapsed || !sel.rangeCount) return void (pick = null);
		const range = sel.getRangeAt(0);
		if (!body.contains(range.commonAncestorContainer)) return void (pick = null);
		const text = sel.toString().trim();
		if (!text) return void (pick = null);
		const top = range.getBoundingClientRect().bottom - panel.getBoundingClientRect().top + panel.scrollTop;
		pick = { quote: quoteOf(body, range, text), top };
	}

	function compose(first = '') {
		if (pick) draft.writing = { ...pick.quote, comment: first };
		pick = null;
	}

	// Plannotator's toolbar: with text selected, typing a character opens the comment with it.
	function typed(e: KeyboardEvent) {
		if (!pick || draft.writing || e.metaKey || e.ctrlKey || e.altKey) return;
		// Typing in a field (focus moved there with Tab, which keeps the selection) is that field's.
		const t = e.target as HTMLElement | null;
		if (t?.closest('input, textarea, select, [contenteditable]:not([contenteditable="false"])')) return;
		if (e.key === 'Escape') pick = null;
		else if (e.key.length === 1) {
			e.preventDefault();
			e.stopPropagation();
			compose(e.key);
		}
	}

	function save() {
		form.comment();
		getSelection()?.removeAllRanges();
	}

	/** Scrolls the panel to a comment's highlight. */
	function jump(a: Annotation) {
		const [r] = rangeOf(body, a);
		if (!r || !panel) return;
		panel.scrollTo({ top: r.getBoundingClientRect().top - panel.getBoundingClientRect().top + panel.scrollTop - 48, behavior: 'smooth' });
	}

	// A/B (2026-12-09): the comment list below the proposal, or in the panel's footer beside the actions.
	const LAYOUT = 'anvil.annotate.comments';
	let layout = $state<'below' | 'footer'>(globalThis.localStorage?.getItem(LAYOUT) === 'footer' ? 'footer' : 'below');
	function setLayout(to: 'below' | 'footer') {
		layout = to;
		localStorage.setItem(LAYOUT, to);
	}
	let list = $state<HTMLElement>();

	// Clicking a highlight opens its comment in a popover, editable there; it stays until its × (or Esc).
	let pop = $state<{ id: string; top: number; left: number } | null>(null);
	/** The popover's width: wide enough to read a comment, never past the panel. */
	const POP = 460;
	function clicked(e: MouseEvent) {
		// A click that ends a selection is the start of a new comment, not a look at one.
		if (draft.writing || !panel || !getSelection()?.isCollapsed) return;
		const a = draft.annotations.find((x) => rangeOf(body, x).some((r) => [...r.getClientRects()].some((b) => e.clientX >= b.left && e.clientX <= b.right && e.clientY >= b.top && e.clientY <= b.bottom)));
		if (!a) return;
		const box = rangeOf(body, a)[0].getBoundingClientRect();
		const at = panel.getBoundingClientRect();
		pop = { id: a.id, top: box.bottom - at.top + panel.scrollTop + 4, left: Math.max(12, Math.min(box.left - at.left, at.width - POP - 12)) };
	}

	$effect(() => highlight(body, draft.annotations));
</script>

<!-- Capture: the terminal beside it must not get the key that opens the comment. -->
<svelte:window onkeydowncapture={typed} />
<svelte:document onselectionchange={() => draft.writing || selected()} />

<div class="flex h-full flex-col overflow-hidden rounded-md border bg-card" role="region" aria-label="Proposed {noun}">
	<div bind:this={panel} class="relative flex min-h-0 flex-1 flex-col gap-3 overflow-auto p-3">
		<div class="flex flex-wrap items-baseline justify-between gap-2">
			<p class="m-0 text-[length:var(--type-caption)] font-medium text-[var(--ds-warning)]">Waiting for you · proposal {proposal.n}</p>
			<div class="flex items-center gap-2 text-[11px] text-muted-foreground">
				{#if draft.annotations.length && layout === 'below'}
					<button type="button" class="font-mono hover:text-foreground" onclick={() => list?.scrollIntoView({ behavior: 'smooth', block: 'start' })}
						>{draft.annotations.length} {draft.annotations.length === 1 ? 'comment' : 'comments'} ↓</button
					>
				{/if}
				<span role="group" aria-label="Comments layout" class="inline-flex overflow-hidden rounded border border-border">
					<button type="button" class="px-1.5 py-0.5 aria-pressed:bg-accent aria-pressed:text-foreground" aria-pressed={layout === 'below'} onclick={() => setLayout('below')}>A</button>
					<button type="button" class="border-l border-border px-1.5 py-0.5 aria-pressed:bg-accent aria-pressed:text-foreground" aria-pressed={layout === 'footer'} onclick={() => setLayout('footer')}>B</button>
				</span>
			</div>
		</div>
		<h2 class="m-0 text-lg font-semibold" data-testid="proposal-title">{proposal.title}</h2>
		<!-- The panel is narrow: the proposal's headings step down to fit it. -->
		<div
			bind:this={body}
			{@attach fences}
			onclick={clicked}
			role="presentation"
			class="anvil-markdown selection:bg-primary/45 selection:text-foreground [&_h1]:text-[18px] [&_h1]:leading-snug [&_h2]:text-[15.5px] [&_h2]:leading-snug [&_h3]:text-[14px] [&_h4]:text-[13.5px]"
			data-testid="proposal-body"
		>
			<!-- eslint-disable-next-line svelte/no-at-html-tags -- rendered and sanitized on the server (anvil_core::markdown) -->
			{@html proposal.bodyHtml}
		</div>
		{#if council}
			<section class="flex flex-col gap-2 rounded-md border p-2" aria-label="Plan council">
				<h3 class="m-0 font-semibold">Plan council</h3>
				{#if !council.reported}
					<p class="m-0 text-[var(--ds-warning)]">The council did not report.</p>
				{:else if !council.challenges.length}
					<p class="m-0 text-muted-foreground">No challenges.</p>
				{/if}
				<Challenges challenges={council.challenges} />
			</section>
		{/if}
		{#if groups.length}
			<section class="flex flex-col gap-2 rounded-md border p-2" aria-label="Parsed groups">
				<h3 class="m-0 font-semibold">As Anvil reads it: {groups.length} {groups.length === 1 ? 'group' : 'groups'}</h3>
				{#each groups as g (g.n)}
					<div>
						<p class="m-0 font-medium">Group {g.n}: {g.title} <span class="text-[length:var(--type-caption)] text-muted-foreground">· facts {g.facts.join(', ')}</span></p>
						<ul class="ml-4 list-disc text-[length:var(--type-control)]">
							{#each g.steps as st (st.id)}
								<li>{st.id} {st.text} <span class="text-muted-foreground">— {st.verify ? st.verify : 'manual'}</span></li>
							{/each}
						</ul>
					</div>
				{/each}
			</section>
		{/if}

		{#if pick}
			<div class="absolute left-3 z-10 rounded-md border bg-popover p-1 shadow" style="top: {pick.top + 4}px">
				<!-- mousedown would clear the selection before the click -->
				<button type="button" class="{btn('primary')} gap-1.5" onmousedown={(e) => e.preventDefault()} onclick={() => compose()}><Icon name="comment" size={14} />Comment</button>
			</div>
		{/if}
		{#if draft.writing}
			<div class="flex flex-col gap-1 rounded-md border p-2" role="group" aria-label="New comment">
				<p class="m-0 truncate text-[length:var(--type-caption)] text-muted-foreground">On “{draft.writing.text}”</p>
				<Editor bind:value={draft.writing.comment} label="Comment" height={110} onsave={save} oncancel={() => (draft.writing = null)} />
				<div class="flex gap-2">
					<button type="button" class={btn()} onclick={save}>Add comment</button>
					<button type="button" class={btn('ghost')} onclick={() => (draft.writing = null)}>Cancel</button>
				</div>
			</div>
		{/if}

		{#if pop}
			{#each draft.annotations.filter((x) => x.id === pop?.id) as a (a.id)}
				<div
					class="absolute z-20 flex max-w-[calc(100%-24px)] flex-col gap-1.5 rounded-md border bg-popover p-2 shadow-lg"
					style="top: {pop.top}px; left: {pop.left}px; width: {POP}px"
					role="dialog"
					aria-label="Comment"
					tabindex="-1"
					onkeydown={(e) => e.key === 'Escape' && !e.defaultPrevented && (pop = null)}
				>
					<button type="button" class="absolute top-1 right-1 grid size-6 place-content-center rounded text-muted-foreground hover:bg-muted hover:text-foreground" aria-label="Close" onclick={() => (pop = null)}
						><Icon name="x" size={14} /></button
					>
					<div class="pr-7"><NoteField bind:value={a.text} label="Comment" onremove={() => (form.remove(a), (pop = null))} /></div>
				</div>
			{/each}
		{/if}

		{#if layout === 'below'}{@render comments('flex flex-col gap-2')}{/if}
	</div>

	<!-- Always in view: the overall comment and the decision. -->
	<footer class="flex flex-col gap-2 border-t border-border bg-card p-3">
		{#if layout === 'footer' && draft.annotations.length}
			<details open class="group/c">
				<summary class="cursor-pointer text-[length:var(--type-caption)] text-muted-foreground">{draft.annotations.length} {draft.annotations.length === 1 ? 'comment' : 'comments'}</summary>
				<div class="mt-1.5 max-h-40 overflow-auto">{@render comments('flex flex-col gap-1.5')}</div>
			</details>
		{/if}
		<NoteField bind:value={draft.overall} label="Overall comment" placeholder="Anything about the {noun} as a whole." />
		{#if groups.length > 1}
			<div class="flex flex-col gap-1">
				<div class="flex flex-wrap items-center gap-2">
					<span class="text-[length:var(--type-control)]">Pull requests</span>
					<SegmentedControl label="Pull requests" items={PRS} value={String(draft.prs)} onchange={(to: string) => (draft.prs = Number(to))} />
				</div>
				<p class="m-0 text-[length:var(--type-caption)] {form.prsHelp.warn ? toneText('warn') : 'text-muted-foreground'}" data-testid={form.prsHelp.warn ? 'one-pr-warning' : undefined}>{form.prsHelp.text}</p>
			</div>
		{/if}
		{#if form.error}<p role="alert" class="m-0 text-[var(--ds-danger)]">{form.error}</p>{/if}
		<div class="flex flex-wrap gap-2">
			<button type="button" class={btn('primary')} disabled={form.busy} onclick={press(form.approve)}>Approve</button>
			<button type="button" class={btn()} disabled={form.busy || !form.all.length} onclick={press(form.approveWithFeedback)}>Approve with feedback</button>
			<button type="button" class={btn()} disabled={form.busy || !form.all.length} onclick={press(form.deny)}>Deny with feedback</button>
			{#if proposal.kind === 'plan'}<button type="button" class={btn()} disabled={form.busy} title={TALK_HINT} onclick={press(form.talk)}>Talk it through</button>{/if}
			{#if form.busy}<span class="self-center text-[length:var(--type-caption)] text-muted-foreground" role="status">Sending…</span>{/if}
		</div>
	</footer>
</div>

{#snippet comments(cls: string)}
	{#if draft.annotations.length}
		<ul bind:this={list} class="m-0 list-none pl-0 {cls}" aria-label="Comments">
			{#each draft.annotations as a (a.id)}
				<li class="rounded-md border p-2 text-[length:var(--type-control)]">
					<button type="button" class="block w-full truncate text-left text-muted-foreground hover:text-foreground" title="Show it in the {noun}" onclick={() => jump(a)}>“{a.originalText}”</button>
					<NoteField bind:value={a.text} label="Comment" onremove={() => form.remove(a)} />
				</li>
			{/each}
		</ul>
	{/if}
{/snippet}
