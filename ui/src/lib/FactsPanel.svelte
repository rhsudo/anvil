<!--
	A goal setup's facts (goals/group-sessions): accept, edit or remove each, choose whether a command checks it, and
	comment. Every fact accepted or removed with no comment accepts them; anything else sends the comments back for the
	agent to revise. When the goal continues another, each fact is marked new, changed or kept, and kept ones arrive
	accepted. After Plannotator's setup-goal fact sheet.
-->
<script lang="ts">
	import { goal } from './api.ts';
	import { startRequest } from './optimistic.ts';
	import { btn, input, textarea } from '@anvil/design-system';
	import { Decision, type Proposal } from '../client/anvil/v1/issue_pb.ts';

	let { proposal }: { proposal: Proposal } = $props();

	type Fact = { id: string; text: string; automated?: boolean };
	type Item = { id: string; text: string; automated: boolean; accepted: boolean; removed: boolean; comment: string; mark: '' | 'new' | 'changed' | 'kept'; editing: boolean };

	let items = $state<Item[]>([]);
	let sending = $state<'pending' | 'failed' | ''>('');
	let error = $state('');

	let seen = '';
	$effect.pre(() => {
		const key = `${proposal.sessionId}/${proposal.n}`;
		if (key === seen) return;
		seen = key;
		const j = JSON.parse(proposal.json || '{}') as { facts?: Fact[]; previous?: Fact[] };
		const previous = j.previous ?? [];
		items = (j.facts ?? []).map((f) => {
			const old = previous.find((p) => p.id === f.id);
			const mark = !previous.length ? '' : !old ? 'new' : old.text.trim() === f.text.trim() ? 'kept' : 'changed';
			return { id: f.id, text: f.text, automated: !!f.automated, accepted: mark === 'kept', removed: false, comment: '', mark, editing: false };
		});
	});

	const open = $derived(items.filter((i) => !i.accepted && !i.removed).length);
	const commented = $derived(items.filter((i) => i.comment.trim()).length);

	function submit() {
		error = '';
		const revise = open > 0 || commented > 0;
		const feedback = revise
			? `# Facts Feedback\n\n${items
					.filter((i) => i.comment.trim() || (!i.accepted && !i.removed))
					.map((i) => `- Fact ${i.id} (“${i.text}”): ${i.comment.trim() || 'not accepted yet'}`)
					.join('\n')}`
			: '';
		const facts = items.map(({ id, text, automated, accepted, removed, comment }) => ({ id, text, automated, accepted, removed, comment }));
		startRequest(
			() => goal.decideGoalProposal({ sessionId: proposal.sessionId, decision: revise ? Decision.DENY : Decision.APPROVE, feedback, json: JSON.stringify({ facts }) }),
			(state, e) => {
				sending = state;
				error = e;
			},
			() => (sending = '')
		);
	}
</script>

<div class="flex h-full flex-col gap-3 overflow-auto rounded-md border bg-card p-3" role="region" aria-label="Facts">
	<p class="text-[length:var(--type-caption)] font-medium text-[var(--ds-warning)]">Waiting for you · facts {proposal.n}</p>
	<ul class="flex flex-col gap-2">
		{#each items as f (f.id)}
			<li class="flex flex-col gap-1 rounded-md border p-2 text-[length:var(--type-control)] {f.removed ? 'opacity-50' : ''}" data-testid="fact">
				<div class="flex items-baseline gap-2">
					<span class="font-medium">{f.id}.</span>
					{#if f.editing}
						<textarea class="{textarea} flex-1" rows="2" aria-label="Fact {f.id}" bind:value={f.text}></textarea>
					{:else}
						<span class="flex-1 {f.removed ? 'line-through' : ''}">{f.text}</span>
					{/if}
					{#if f.mark}<span class="text-[length:var(--type-caption)] text-muted-foreground">{f.mark}</span>{/if}
				</div>
				<div class="flex flex-wrap items-center gap-3">
					<label class="flex items-center gap-1"><input type="checkbox" bind:checked={f.accepted} disabled={f.removed} /> Accept</label>
					<label class="flex items-center gap-1"><input type="checkbox" bind:checked={f.automated} /> Automated check</label>
					<button type="button" class={btn('ghost')} onclick={() => (f.editing = !f.editing)}>{f.editing ? 'Done' : 'Edit'}</button>
					<button type="button" class={btn('ghost')} onclick={() => ((f.removed = !f.removed), (f.accepted = false))}>{f.removed ? 'Restore' : 'Remove'}</button>
				</div>
				<input class={input} aria-label="Comment on fact {f.id}" placeholder="Comment" bind:value={f.comment} />
			</li>
		{/each}
	</ul>
	<p class="text-[length:var(--type-caption)] text-muted-foreground">
		{open || commented ? `${open} not decided, ${commented} commented: sending asks the agent to revise.` : 'All decided: sending accepts them.'}
	</p>
	{#if error}<p role="alert" class="text-[var(--ds-danger)]">{error}</p>{/if}
	<div class="flex gap-2">
		<button type="button" class={btn('primary')} disabled={sending === 'pending'} onclick={submit}>{open || commented ? 'Send for revision' : 'Accept facts'}</button>
		{#if sending === 'pending'}<span class="self-center text-[length:var(--type-caption)] text-muted-foreground" role="status">Sending…</span>{/if}
	</div>
</div>
