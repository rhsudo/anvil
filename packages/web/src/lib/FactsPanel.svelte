<!--
	A goal setup's facts (goals/group-sessions), after Plannotator's fact review (GoalSetupSurface.tsx, FactsSurface):
	one row each with its status dot and icon actions (accept, edit, comment, auto-verify, remove), Accept all and a
	count in the header. Removed facts fold into a line at the end, each with Restore. Every fact accepted or removed with no comment accepts them; anything else sends the comments back for the
	agent to revise. When the goal continues another, each fact is marked new, changed or kept, and kept ones arrive
	accepted. After Plannotator's setup-goal fact sheet. Talk it through sends the facts as they stand, as drafts, and
	moves the talk to the terminal.
-->
<script lang="ts">
	import { goal } from './api.ts';
	import { startRequest } from './optimistic.ts';
	import { btn, Icon, type IconName } from '@anvil/design-system';
	import Editor from './Editor.svelte';
	import NoteField from './NoteField.svelte';
	import { TALK_HINT } from './board.ts';
	import { Decision, type Proposal } from '../client/anvil/v1/issue_pb.ts';

	let { proposal }: { proposal: Proposal } = $props();

	type Fact = { id: string; text: string; automated?: boolean; test?: string };
	type Item = { id: string; text: string; test: string; automated: boolean; accepted: boolean; removed: boolean; comment: string; mark: '' | 'new' | 'changed' | 'kept'; editing: boolean; draft: string; commenting: boolean };

	let items = $state<Item[]>([]);
	let overall = $state('');
	let sending = $state<'pending' | 'failed' | ''>('');
	let error = $state('');

	let seen = '';
	$effect.pre(() => {
		const key = `${proposal.sessionId}/${proposal.n}`;
		if (key === seen) return;
		seen = key;
		overall = '';
		const j = JSON.parse(proposal.json || '{}') as { facts?: Fact[]; previous?: Fact[] };
		const previous = j.previous ?? [];
		items = (j.facts ?? []).map((f) => {
			const old = previous.find((p) => p.id === f.id);
			const mark = !previous.length ? '' : !old ? 'new' : old.text.trim() === f.text.trim() ? 'kept' : 'changed';
			return { id: f.id, text: f.text, test: f.test ?? '', automated: !!f.automated, accepted: mark === 'kept', removed: false, comment: '', mark, editing: false, draft: '', commenting: false };
		});
	});

	const open = $derived(items.filter((i) => !i.accepted && !i.removed).length);
	const commented = $derived(items.filter((i) => i.comment.trim()).length);

	function submit(talk = false) {
		error = '';
		const revise = open > 0 || commented > 0;
		// Talked through, each fact's comment goes with its draft.
		const about =
			revise && !talk
				? `# Facts Feedback\n\n${items
					.filter((i) => i.comment.trim() || (!i.accepted && !i.removed))
					.map((i) => `- Fact ${i.id} (“${i.text}”): ${i.comment.trim() || 'not accepted yet'}`)
					.join('\n')}`
				: '';
		const feedback = [about, overall.trim()].filter(Boolean).join('\n\n');
		const decision = talk ? Decision.TALK : revise ? Decision.DENY : Decision.APPROVE;
		const facts = items.map(({ id, text, test, automated, accepted, removed, comment }) => ({ id, text, test, automated, accepted, removed, comment }));
		startRequest(
			() => goal.decideGoalProposal({ sessionId: proposal.sessionId, decision, feedback, json: JSON.stringify({ facts }) }),
			(state, e) => {
				sending = state;
				error = e;
			},
			() => (sending = '')
		);
	}
	function keep(f: Item) {
		if (f.draft.trim()) f.text = f.draft;
		f.editing = false;
	}
	const live = $derived(items.filter((i) => !i.removed));
	const removed = $derived(items.filter((i) => i.removed));
	const accepted = $derived(live.filter((i) => i.accepted).length);
	let help = $state(false);

	const HELP: { icon: IconName; label: string; text: string }[] = [
		{ icon: 'check', label: 'Accept', text: 'Accepted facts become part of the goal’s fact sheet.' },
		{ icon: 'edit', label: 'Edit', text: 'Change the fact’s words before accepting. Click again to finish.' },
		{ icon: 'comment', label: 'Comment', text: 'A note for the agent on this fact; any comment sends the facts back for revision.' },
		{ icon: 'flask', label: 'Auto-verify', text: 'A command can check it: the plan must give it a real test command, not a manual check.' },
		{ icon: 'trash', label: 'Remove', text: 'Drop the fact; it is not in the fact sheet or the plan. Restore brings it back.' }
	];
	const tool = 'inline-flex size-7 items-center justify-center rounded-md text-muted-foreground transition-colors';
</script>

<div class="flex h-full flex-col overflow-auto rounded-md border bg-card" role="region" aria-label="Facts">
	<header class="flex flex-wrap items-center justify-between gap-2 px-3 pt-3 pb-2">
		<p class="m-0 flex items-baseline gap-2 text-[length:var(--type-caption)] font-medium text-[var(--ds-warning)]">
			Waiting for you · facts {proposal.n}
			<button type="button" class="font-normal text-muted-foreground hover:text-foreground" aria-expanded={help} onclick={() => (help = !help)}>help</button>
		</p>
		<div class="flex items-center gap-2">
			<button
				type="button"
				class="inline-flex items-center gap-1.5 rounded-md px-2 py-1 text-[12px] font-medium text-[var(--ds-success)] hover:bg-[var(--ds-success)]/10 disabled:opacity-50"
				disabled={!live.length}
				onclick={() => live.forEach((f) => (f.accepted = true))}><Icon name="check" size={14} />Accept all</button
			>
			<span class="font-mono text-[11px] text-muted-foreground" data-testid="accepted">{accepted}/{live.length} accepted</span>
		</div>
	</header>
	{#if help}
		<ul class="m-0 flex list-none flex-col gap-2 border-t border-border/60 bg-muted/20 px-3 py-2.5 pl-3" aria-label="Fact actions">
			{#each HELP as h (h.label)}
				<li class="flex items-start gap-2.5"><Icon name={h.icon} size={15} class="mt-0.5 text-muted-foreground" /><span class="text-[12px]"><span class="font-medium">{h.label}</span> <span class="text-muted-foreground">{h.text}</span></span></li>
			{/each}
		</ul>
	{/if}
	<ul class="m-0 list-none pl-0">
		{#each live as f (f.id)}
			<li class="flex flex-wrap items-start gap-2.5 border-t border-border/60 px-3 py-2.5" data-testid="fact">
				<button type="button" class="mt-px shrink-0" aria-label="{f.accepted ? 'Unaccept' : 'Accept'} fact {f.id}" onclick={() => (f.accepted = !f.accepted)}>
					<span
						class="flex size-[18px] items-center justify-center rounded-full text-[10px] font-bold {f.accepted ? 'bg-[var(--ds-success)] text-background' : 'border-[1.5px] border-muted-foreground/30'}"
						>{f.accepted ? '✓' : ''}</span
					>
				</button>
				<div class="min-w-0 flex-1">
					{#if f.editing}
						<!-- The edit is a copy: Save keeps it, Cancel leaves the fact as it was. -->
						<Editor bind:value={f.draft} label="Fact {f.id}" height={90} onsave={() => keep(f)} oncancel={() => (f.editing = false)} />
						<div class="mt-1.5 flex gap-1">
							<button type="button" class={btn()} onclick={() => keep(f)}>Save</button>
							<button type="button" class={btn('ghost')} onclick={() => (f.editing = false)}>Cancel</button>
						</div>
					{:else}
						<p class="m-0 text-[13.5px] leading-snug"><span class="mr-1 font-mono text-[11px] text-muted-foreground">{f.id}</span>{f.text}</p>
					{/if}
					{#if f.test}<p class="m-0 mt-0.5 font-mono text-[11px] text-muted-foreground" data-testid="fact-test">{f.test}</p>{/if}
					<div class="mt-1 flex flex-wrap gap-1.5 empty:hidden">
						{#if f.automated}<span class="inline-flex items-center gap-1 text-[11px] text-primary"><Icon name="flask" size={12} />auto-verify</span>{/if}
						{#if f.mark}<span class="text-[11px] text-muted-foreground">{f.mark}</span>{/if}
					</div>
				</div>
				<div class="flex shrink-0 items-center gap-0.5">
					<button
						type="button"
						class="{tool} {f.accepted ? 'bg-[var(--ds-success)]/15 text-[var(--ds-success)]' : 'hover:bg-[var(--ds-success)]/10 hover:text-[var(--ds-success)]'}"
						title={f.accepted ? 'Unaccept' : 'Accept'}
						aria-pressed={f.accepted}
						aria-label="Accept fact {f.id}"
						onclick={() => (f.accepted = !f.accepted)}><Icon name="check" size={14} /></button
					>
					<button
						type="button"
						class="{tool} {f.editing ? 'bg-primary/10 text-primary' : 'hover:bg-muted hover:text-foreground'}"
						title={f.editing ? 'Done editing' : 'Edit'}
						aria-pressed={f.editing}
						aria-label="Edit fact {f.id}"
						onclick={() => (f.editing ? (f.editing = false) : ((f.draft = f.text), (f.editing = true)))}><Icon name="edit" size={14} /></button
					>
					<button
						type="button"
						class="{tool} {f.comment.trim() || f.commenting ? 'bg-primary/10 text-primary' : 'hover:bg-muted hover:text-foreground'}"
						title="Comment"
						aria-label="Comment on fact {f.id}"
						onclick={() => (f.commenting = true)}><Icon name="comment" size={14} /></button
					>
					<button
						type="button"
						class="{tool} {f.automated ? 'bg-primary/10 text-primary' : 'hover:bg-muted hover:text-foreground'}"
						title={f.automated ? 'Turn off auto-verify' : 'Auto-verify: a command checks it'}
						aria-pressed={f.automated}
						aria-label="Auto-verify fact {f.id}"
						onclick={() => (f.automated = !f.automated)}><Icon name="flask" size={14} /></button
					>
					<button
						type="button"
						class="{tool} hover:bg-[var(--ds-danger)]/10 hover:text-[var(--ds-danger)]"
						title="Remove"
						aria-label="Remove fact {f.id}"
						onclick={() => ((f.removed = true), (f.accepted = false))}><Icon name="trash" size={14} /></button
					>
				</div>
				<!-- The comment runs the row's full width, under its text and actions. -->
				{#if f.commenting || f.comment.trim()}
					<div class="basis-full">
						<NoteField bind:value={f.comment} label="Comment" placeholder="A note for the agent on this fact" start={f.commenting} ondone={() => (f.commenting = false)} />
					</div>
				{/if}
			</li>
		{:else}
			<li class="border-t border-border/60 px-4 py-8 text-center text-[length:var(--type-control)] text-muted-foreground">All facts have been removed.</li>
		{/each}
	</ul>
	{#if removed.length}
		<details class="border-t border-border/60 px-3 py-2 text-[12px] text-muted-foreground">
			<summary class="cursor-pointer">{removed.length} removed</summary>
			<ul class="m-0 mt-1.5 flex list-none flex-col gap-1 pl-0">
				{#each removed as f (f.id)}
					<li class="flex items-baseline gap-2" data-testid="removed-fact">
						<span class="min-w-0 flex-1 line-through">{f.id}. {f.text}</span>
						<button type="button" class={btn('ghost')} onclick={() => (f.removed = false)}>Restore</button>
					</li>
				{/each}
			</ul>
		</details>
	{/if}
	<footer class="mt-auto flex flex-col gap-2 border-t border-border/60 px-3 py-3">
		<p class="m-0 text-[length:var(--type-caption)] text-muted-foreground">
			{open || commented ? `${open} not decided, ${commented} commented: sending asks the agent to revise.` : 'All decided: sending accepts them.'}
		</p>
		{#if error}<p role="alert" class="m-0 text-[var(--ds-danger)]">{error}</p>{/if}
		<NoteField bind:value={overall} label="Overall note" placeholder="Anything about the facts as a whole" />
		<div class="flex flex-wrap gap-2">
			<button type="button" class={btn('primary')} disabled={sending === 'pending'} onclick={() => submit()}>{open || commented ? 'Send for revision' : 'Accept facts'}</button>
			<button type="button" class={btn()} disabled={sending === 'pending'} title={TALK_HINT} onclick={() => submit(true)}>Talk it through</button>
			{#if sending === 'pending'}<span class="self-center text-[length:var(--type-caption)] text-muted-foreground" role="status">Sending…</span>{/if}
		</div>
	</footer>
</div>
