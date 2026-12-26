<!--
	The issue an agent proposed, waiting for your decision (goals/new-issue): select text to comment on it, add an
	overall comment, then Approve, Approve with feedback or Deny with feedback. Your decision and the feedback are the
	agent's `propose_issue` answer. A narrow port of Plannotator's annotate view (packages/ui: Viewer, CommentPopover,
	AnnotationPanel; MIT License, Copyright (c) Plannotator contributors): see docs/parity.md for what was left out.
	A goal's plan (goals/group-sessions, `kind` plan) is reviewed the same way, with its parsed groups and steps below.
-->
<script lang="ts">
	import { goal, issue } from './api.ts';
	import Editor from './Editor.svelte';
	import NoteField from './NoteField.svelte';
	import { TALK_HINT } from './board.ts';
	import { exportAnnotations, type Annotation } from './annotations.ts';
	import { fences } from './diagrams/fences.ts';
	import { startRequest } from './optimistic.ts';
	import { btn, Icon, SegmentedControl, toneText } from '@anvil/design-system';
	import { GoalPrs } from '../client/anvil/v1/goal_pb.ts';
	import { PRS } from './goalPrs.ts';
	import { Decision, type Proposal } from '../client/anvil/v1/issue_pb.ts';

	let { proposal, onapproved }: { proposal: Proposal; onapproved?: (issueId: string) => void } = $props();

	let annotations = $state<Annotation[]>([]);
	let overall = $state('');
	let pick = $state<{ text: string; offset: number; length: number; top: number } | null>(null);
	let draft = $state<{ text: string; offset: number; length: number; comment: string } | null>(null);
	let sending = $state<'pending' | 'failed' | ''>('');
	let error = $state('');
	let body = $state<HTMLDivElement>();
	let panel = $state<HTMLDivElement>();

	/** How many pull requests the goal opens: a choice from two groups on, one per group until the reader picks. */
	let prs = $state(GoalPrs.PER_GROUP);

	// A newer proposal (after a deny) starts with no annotations.
	let seen = '';
	$effect.pre(() => {
		const key = `${proposal.sessionId}/${proposal.n}`;
		if (key !== seen) {
			seen = key;
			annotations = [];
			overall = '';
			pick = draft = null;
			prs = GoalPrs.PER_GROUP;
		}
	});

	// A group's plan-mode plan (`kind` draft, goals/workflow-in-app) is decided like a goal's plan, without groups.
	// So is a step's corrected verify. Only an issue's proposal goes to the issues service.
	const forIssue = $derived(proposal.kind === 'issue');
	const correction = $derived(proposal.kind === 'verify');
	const noun = $derived(correction ? 'verify correction' : proposal.kind);
	type Groups = { groups: { n: number; title: string; facts: string[]; steps: { id: string; text: string; verify?: string | null }[] }[] };
	// The plan council's word on a goal plan (goals/council.rs), read before the plan reached the reader.
	type Council = { council?: { reported: boolean; challenges: { id: string; text: string; resolution: string }[] } };
	const parsed = $derived(proposal.kind === 'plan' ? (JSON.parse(proposal.json || '{}') as Partial<Groups> & Council) : {});
	const groups = $derived(parsed.groups ?? []);
	const council = $derived(parsed.council);

	const all = $derived<Annotation[]>(
		overall.trim() ? [{ id: 'overall', type: 'GLOBAL_COMMENT', originalText: '', text: overall, offset: 0 }, ...annotations] : annotations
	);

	function selected() {
		const sel = getSelection();
		if (!body || !panel || !sel || sel.isCollapsed || !sel.rangeCount) return void (pick = null);
		const range = sel.getRangeAt(0);
		if (!body.contains(range.commonAncestorContainer)) return void (pick = null);
		const text = sel.toString().trim();
		if (!text) return void (pick = null);
		const before = document.createRange();
		before.setStart(body, 0);
		before.setEnd(range.startContainer, range.startOffset);
		const top = range.getBoundingClientRect().bottom - panel.getBoundingClientRect().top + panel.scrollTop;
		// Range text matches the body's textContent, which the highlight walks; the selection's text (with line breaks
		// between blocks) is what the agent is quoted.
		pick = { text, offset: before.toString().length, length: range.toString().length, top };
	}

	function compose(first = '') {
		if (pick) draft = { text: pick.text, offset: pick.offset, length: pick.length, comment: first };
		pick = null;
	}

	// Plannotator's toolbar: with text selected, typing a character opens the comment with it.
	function typed(e: KeyboardEvent) {
		if (!pick || draft || e.metaKey || e.ctrlKey || e.altKey) return;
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
		if (!draft) return;
		annotations = [...annotations, { id: crypto.randomUUID(), type: 'COMMENT', originalText: draft.text, text: draft.comment, offset: draft.offset, length: draft.length }];
		draft = null;
		getSelection()?.removeAllRanges();
	}

	// Each comment's text is marked in the proposal with the CSS Custom Highlight API, leaving the rendered HTML as is.
	/** The comment's text in the rendered proposal, found by its offset in the body's text. */
	function rangeOf(a: Annotation): Range[] {
		if (!body) return [];
		const nodes: Text[] = [];
		const walk = document.createTreeWalker(body, NodeFilter.SHOW_TEXT);
		while (walk.nextNode()) nodes.push(walk.currentNode as Text);
		const at = (pos: number): [Text, number] | undefined => {
			for (const n of nodes) {
				if (pos >= 0 && pos <= n.length) return [n, pos];
				pos -= n.length;
			}
		};
		const start = at(a.offset);
		const end = at(a.offset + (a.length ?? a.originalText.length));
		if (!start || !end) return [];
		const r = document.createRange();
		r.setStart(...start);
		r.setEnd(...end);
		return [r];
	}

	/** Scrolls the panel to a comment's highlight. */
	function jump(a: Annotation) {
		const [r] = rangeOf(a);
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
		if (draft || !panel || !getSelection()?.isCollapsed) return;
		const a = annotations.find((x) => rangeOf(x).some((r) => [...r.getClientRects()].some((b) => e.clientX >= b.left && e.clientX <= b.right && e.clientY >= b.top && e.clientY <= b.bottom)));
		if (!a) return;
		const box = rangeOf(a)[0].getBoundingClientRect();
		const at = panel.getBoundingClientRect();
		pop = { id: a.id, top: box.bottom - at.top + panel.scrollTop + 4, left: Math.max(12, Math.min(box.left - at.left, at.width - POP - 12)) };
	}

	$effect(() => {
		if (!body || typeof CSS === 'undefined' || !('highlights' in CSS)) return;
		const ranges = annotations.flatMap(rangeOf);
		CSS.highlights.set('anvil-annotation', new Highlight(...ranges));
		return () => CSS.highlights.delete('anvil-annotation');
	});

	function decide(decision: Decision) {
		error = '';
		const about: [string, string] = forIssue ? ['Issue Feedback', 'issue'] : correction ? ['Verify Feedback', 'verify correction'] : ['Plan Feedback', 'plan'];
		const feedback = decision === Decision.APPROVE || (decision === Decision.TALK && !all.length) ? '' : exportAnnotations(all, ...about);
		startRequest(
			async () => {
				const { issueId, sessionId } = proposal;
				const choice = groups.length > 1 && decision !== Decision.DENY && decision !== Decision.TALK ? prs : GoalPrs.UNSPECIFIED;
				if (!forIssue) return void (await goal.decideGoalProposal({ sessionId, decision, feedback, prs: choice }));
				await issue.decideProposal({ sessionId, decision, feedback });
				if (decision !== Decision.DENY) onapproved?.(issueId);
			},
			(state, e) => {
				sending = state;
				error = e;
			},
			() => (sending = '')
		);
	}
</script>

<!-- Capture: the terminal beside it must not get the key that opens the comment. -->
<svelte:window onkeydowncapture={typed} />
<svelte:document onselectionchange={() => draft || selected()} />

<div class="flex h-full flex-col overflow-hidden rounded-md border bg-card" role="region" aria-label="Proposed {noun}">
	<div bind:this={panel} class="relative flex min-h-0 flex-1 flex-col gap-3 overflow-auto p-3">
		<div class="flex flex-wrap items-baseline justify-between gap-2">
			<p class="m-0 text-[length:var(--type-caption)] font-medium text-[var(--ds-warning)]">Waiting for you · proposal {proposal.n}</p>
			<div class="flex items-center gap-2 text-[11px] text-muted-foreground">
				{#if annotations.length && layout === 'below'}
					<button type="button" class="font-mono hover:text-foreground" onclick={() => list?.scrollIntoView({ behavior: 'smooth', block: 'start' })}
						>{annotations.length} {annotations.length === 1 ? 'comment' : 'comments'} ↓</button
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
				{#each council.challenges as c (c.id)}
					<div data-testid="challenge">
						<p class="m-0 whitespace-pre-wrap">{c.id}. {c.text}</p>
						<p class="m-0 ml-4 text-[length:var(--type-control)] whitespace-pre-wrap"><span class="text-muted-foreground">Resolution:</span> {c.resolution}</p>
					</div>
				{/each}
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
		{#if draft}
			<div class="flex flex-col gap-1 rounded-md border p-2" role="group" aria-label="New comment">
				<p class="m-0 truncate text-[length:var(--type-caption)] text-muted-foreground">On “{draft.text}”</p>
				<Editor bind:value={draft.comment} label="Comment" height={110} onsave={save} oncancel={() => (draft = null)} />
				<div class="flex gap-2">
					<button type="button" class={btn()} onclick={save}>Add comment</button>
					<button type="button" class={btn('ghost')} onclick={() => (draft = null)}>Cancel</button>
				</div>
			</div>
		{/if}

		{#if pop}
			{#each annotations.filter((x) => x.id === pop?.id) as a (a.id)}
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
					<div class="pr-7"><NoteField bind:value={a.text} label="Comment" onremove={() => ((annotations = annotations.filter((x) => x.id !== a.id)), (pop = null))} /></div>
				</div>
			{/each}
		{/if}

		{#if layout === 'below'}{@render comments('flex flex-col gap-2')}{/if}
	</div>

	<!-- Always in view: the overall comment and the decision. -->
	<footer class="flex flex-col gap-2 border-t border-border bg-card p-3">
		{#if layout === 'footer' && annotations.length}
			<details open class="group/c">
				<summary class="cursor-pointer text-[length:var(--type-caption)] text-muted-foreground">{annotations.length} {annotations.length === 1 ? 'comment' : 'comments'}</summary>
				<div class="mt-1.5 max-h-40 overflow-auto">{@render comments('flex flex-col gap-1.5')}</div>
			</details>
		{/if}
		<NoteField bind:value={overall} label="Overall comment" placeholder="Anything about the {noun} as a whole." />
		{#if groups.length > 1}
			<div class="flex flex-col gap-1">
				<div class="flex flex-wrap items-center gap-2">
					<span class="text-[length:var(--type-control)]">Pull requests</span>
					<SegmentedControl label="Pull requests" items={PRS} value={String(prs)} onchange={(to: string) => (prs = Number(to))} />
				</div>
				{#if prs === GoalPrs.PER_GROUP}
					<p class="m-0 text-[length:var(--type-caption)] text-muted-foreground">Each builds on the one before. They merge oldest first, while later groups are built.</p>
				{:else if groups.length > 2}
					<p class="m-0 text-[length:var(--type-caption)] {toneText('warn')}" data-testid="one-pr-warning">All {groups.length} groups land in one pull request: it is large to review, and nothing merges before the last group.</p>
				{:else}
					<p class="m-0 text-[length:var(--type-caption)] text-muted-foreground">Nothing merges before the last group.</p>
				{/if}
			</div>
		{/if}
		{#if error}<p role="alert" class="m-0 text-[var(--ds-danger)]">{error}</p>{/if}
		<div class="flex flex-wrap gap-2">
			<button type="button" class={btn('primary')} disabled={sending === 'pending'} onclick={() => decide(Decision.APPROVE)}>Approve</button>
			<button type="button" class={btn()} disabled={sending === 'pending' || !all.length} onclick={() => decide(Decision.APPROVE_WITH_FEEDBACK)}>Approve with feedback</button>
			<button type="button" class={btn()} disabled={sending === 'pending' || !all.length} onclick={() => decide(Decision.DENY)}>Deny with feedback</button>
			{#if proposal.kind === 'plan'}<button type="button" class={btn()} disabled={sending === 'pending'} title={TALK_HINT} onclick={() => decide(Decision.TALK)}>Talk it through</button>{/if}
			{#if sending === 'pending'}<span class="self-center text-[length:var(--type-caption)] text-muted-foreground" role="status">Sending…</span>{/if}
		</div>
	</footer>
</div>

{#snippet comments(cls: string)}
	{#if annotations.length}
		<ul bind:this={list} class="m-0 list-none pl-0 {cls}" aria-label="Comments">
			{#each annotations as a (a.id)}
				<li class="rounded-md border p-2 text-[length:var(--type-control)]">
					<button type="button" class="block w-full truncate text-left text-muted-foreground hover:text-foreground" title="Show it in the {noun}" onclick={() => jump(a)}>“{a.originalText}”</button>
					<NoteField bind:value={a.text} label="Comment" onremove={() => (annotations = annotations.filter((x) => x.id !== a.id))} />
				</li>
			{/each}
		</ul>
	{/if}
{/snippet}
