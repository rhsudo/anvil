<!--
	The issue an agent proposed, waiting for your decision (goals/new-issue): select text to comment on it, add an
	overall comment, then Approve, Approve with feedback or Deny with feedback. Your decision and the feedback are the
	agent's `propose_issue` answer. A narrow port of Plannotator's annotate view (packages/ui: Viewer, CommentPopover,
	AnnotationPanel; MIT License, Copyright (c) Plannotator contributors): see docs/parity.md for what was left out.
	A goal's plan (goals/group-sessions, `kind` plan) is reviewed the same way, with its parsed groups and steps below.
-->
<script lang="ts">
	import { goal, issue } from './api.ts';
	import { exportAnnotations, type Annotation } from './annotations.ts';
	import { fences } from './diagrams/fences.ts';
	import { startRequest } from './optimistic.ts';
	import { btn, fieldLabel, textarea } from '@anvil/design-system';
	import { Decision, type Proposal } from '../client/anvil/v1/issue_pb.ts';

	let { proposal, onapproved }: { proposal: Proposal; onapproved?: (issueId: string) => void } = $props();

	let annotations = $state<Annotation[]>([]);
	let overall = $state('');
	let pick = $state<{ text: string; offset: number; length: number; top: number } | null>(null);
	let draft = $state<{ text: string; offset: number; length: number; comment: string } | null>(null);
	let editing = $state('');
	let sending = $state<'pending' | 'failed' | ''>('');
	let error = $state('');
	let body = $state<HTMLDivElement>();
	let panel = $state<HTMLDivElement>();

	// A newer proposal (after a deny) starts with no annotations.
	let seen = '';
	$effect.pre(() => {
		const key = `${proposal.sessionId}/${proposal.n}`;
		if (key !== seen) {
			seen = key;
			annotations = [];
			overall = '';
			pick = draft = null;
		}
	});

	// A group's plan-mode plan (`kind` draft, goals/workflow-in-app) is decided like a goal's plan, without groups.
	const groupPlan = $derived(proposal.kind === 'draft');
	const plan = $derived(proposal.kind === 'plan' || groupPlan);
	const noun = $derived(groupPlan ? 'draft' : plan ? 'plan' : 'issue');
	type Groups = { groups: { n: number; title: string; facts: string[]; steps: { id: string; text: string; verify?: string | null }[] }[] };
	const groups = $derived<Groups['groups']>(proposal.kind === 'plan' ? (JSON.parse(proposal.json || '{}') as Groups).groups ?? [] : []);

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

	function keys(e: KeyboardEvent, ok: () => void, cancel: () => void) {
		if (e.key === 'Enter' && (e.metaKey || e.ctrlKey) && !e.isComposing) {
			e.preventDefault();
			ok();
		} else if (e.key === 'Escape') cancel();
	}

	// Each comment's text is marked in the proposal with the CSS Custom Highlight API, leaving the rendered HTML as is.
	$effect(() => {
		if (!body || typeof CSS === 'undefined' || !('highlights' in CSS)) return;
		const nodes: Text[] = [];
		const walk = document.createTreeWalker(body, NodeFilter.SHOW_TEXT);
		while (walk.nextNode()) nodes.push(walk.currentNode as Text);
		const at = (pos: number): [Text, number] | undefined => {
			for (const n of nodes) {
				if (pos >= 0 && pos <= n.length) return [n, pos];
				pos -= n.length;
			}
		};
		const ranges = annotations.flatMap((a) => {
			const start = at(a.offset);
			const end = at(a.offset + (a.length ?? a.originalText.length));
			if (!start || !end) return [];
			const r = document.createRange();
			r.setStart(...start);
			r.setEnd(...end);
			return [r];
		});
		CSS.highlights.set('anvil-annotation', new Highlight(...ranges));
		return () => CSS.highlights.delete('anvil-annotation');
	});

	function decide(decision: Decision) {
		error = '';
		const feedback = decision === Decision.APPROVE ? '' : plan ? exportAnnotations(all, 'Plan Feedback', 'plan') : exportAnnotations(all);
		startRequest(
			async () => {
				const { issueId, sessionId } = proposal;
				if (plan) return void (await goal.decideGoalProposal({ sessionId, decision, feedback }));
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

<div bind:this={panel} class="relative flex h-full flex-col gap-3 overflow-auto rounded-md border bg-card p-3" role="region" aria-label="Proposed {noun}">
	<p class="text-[length:var(--type-caption)] font-medium text-[var(--ds-warning)]">Waiting for you · proposal {proposal.n}</p>
	<h2 class="text-lg font-semibold" data-testid="proposal-title">{proposal.title}</h2>
	<div bind:this={body} {@attach fences} class="anvil-markdown" data-testid="proposal-body">
		<!-- eslint-disable-next-line svelte/no-at-html-tags -- rendered and sanitized on the server (anvil_core::markdown) -->
		{@html proposal.bodyHtml}
	</div>
	{#if groups.length}
		<section class="flex flex-col gap-2 rounded-md border p-2" aria-label="Parsed groups">
			<h3 class="font-semibold">As Anvil reads it: {groups.length} {groups.length === 1 ? 'group' : 'groups'}</h3>
			{#each groups as g (g.n)}
				<div>
					<p class="font-medium">Group {g.n}: {g.title} <span class="text-[length:var(--type-caption)] text-muted-foreground">· facts {g.facts.join(', ')}</span></p>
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
			<button type="button" class={btn('ghost')} onmousedown={(e) => e.preventDefault()} onclick={() => compose()}>Comment</button>
		</div>
	{/if}
	{#if draft}
		<div class="flex flex-col gap-1 rounded-md border p-2" role="group" aria-label="New comment">
			<p class="truncate text-[length:var(--type-caption)] text-muted-foreground">On “{draft.text}”</p>
			<textarea
				class={textarea}
				rows="3"
				aria-label="Comment"
				{@attach (el: HTMLTextAreaElement) => el.focus()}
				bind:value={draft.comment}
				onkeydown={(e) => keys(e, save, () => (draft = null))}
			></textarea>
			<div class="flex gap-2">
				<button type="button" class={btn()} onclick={save}>Add comment</button>
				<button type="button" class={btn('ghost')} onclick={() => (draft = null)}>Cancel</button>
			</div>
		</div>
	{/if}

	{#if annotations.length}
		<ul class="flex flex-col gap-2" aria-label="Comments">
			{#each annotations as a (a.id)}
				<li class="rounded-md border p-2 text-[length:var(--type-control)]">
					<p class="truncate text-muted-foreground">“{a.originalText}”</p>
					{#if editing === a.id}
						<textarea class={textarea} rows="2" aria-label="Edit comment" bind:value={a.text} onkeydown={(e) => keys(e, () => (editing = ''), () => (editing = ''))}></textarea>
					{:else if a.text}
						<p>{a.text}</p>
					{/if}
					<div class="flex gap-1">
						<button type="button" class={btn('ghost')} onclick={() => (editing = editing === a.id ? '' : a.id)}>{editing === a.id ? 'Done' : 'Edit'}</button>
						<button type="button" class={btn('ghost')} onclick={() => (annotations = annotations.filter((x) => x.id !== a.id))}>Delete</button>
					</div>
				</li>
			{/each}
		</ul>
	{/if}

	<label class="flex flex-col gap-1">
		<span class={fieldLabel}>Overall comment</span>
		<textarea class={textarea} rows="3" bind:value={overall} placeholder="Anything about the {noun} as a whole."></textarea>
	</label>

	{#if error}<p role="alert" class="text-[var(--ds-danger)]">{error}</p>{/if}
	<div class="flex flex-wrap gap-2">
		<button type="button" class={btn('primary')} disabled={sending === 'pending'} onclick={() => decide(Decision.APPROVE)}>Approve</button>
		<button type="button" class={btn()} disabled={sending === 'pending' || !all.length} onclick={() => decide(Decision.APPROVE_WITH_FEEDBACK)}>Approve with feedback</button>
		<button type="button" class={btn()} disabled={sending === 'pending' || !all.length} onclick={() => decide(Decision.DENY)}>Deny with feedback</button>
		{#if sending === 'pending'}<span class="self-center text-[length:var(--type-caption)] text-muted-foreground" role="status">Sending…</span>{/if}
	</div>
</div>
