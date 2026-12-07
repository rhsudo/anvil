<!--
	A goal setup's interview (goals/group-sessions): the agent's questions beside the terminal, each with options and
	its recommended answer preselected, an answer of your own and a note. Submit sends the answers to the agent's
	`propose_interview` call. After Plannotator's setup-goal interview.
-->
<script lang="ts">
	import { goal } from './api.ts';
	import { startRequest } from './optimistic.ts';
	import { btn, fieldLabel, input, textarea } from '@anvil/design-system';
	import { Decision, type Proposal } from '../client/anvil/v1/issue_pb.ts';

	let { proposal }: { proposal: Proposal } = $props();

	type Question = { id: string; prompt: string; description?: string; options?: { id: string; label: string }[]; recommended?: string[]; multiple?: boolean };
	type Answer = { selected: string[]; custom: string; note: string };

	const questions = $derived<Question[]>((JSON.parse(proposal.json || '{}') as { questions?: Question[] }).questions ?? []);
	let answers = $state<Record<string, Answer>>({});
	let sending = $state<'pending' | 'failed' | ''>('');
	let error = $state('');

	// A new interview starts from the recommended answers.
	let seen = '';
	$effect.pre(() => {
		const key = `${proposal.sessionId}/${proposal.n}`;
		if (key === seen) return;
		seen = key;
		answers = Object.fromEntries(questions.map((q) => [q.id, { selected: [...(q.recommended ?? [])], custom: '', note: '' }]));
	});

	function toggle(q: Question, option: string) {
		const a = answers[q.id];
		if (q.multiple) a.selected = a.selected.includes(option) ? a.selected.filter((o) => o !== option) : [...a.selected, option];
		else a.selected = [option];
	}

	function submit() {
		error = '';
		const result = questions.map((q) => {
			const a = answers[q.id];
			const labels = (q.options ?? []).filter((o) => a.selected.includes(o.id)).map((o) => o.label);
			if (a.custom.trim()) labels.push(a.custom.trim());
			return { questionId: q.id, prompt: q.prompt, selected: a.selected, answer: labels.join('; '), note: a.note };
		});
		startRequest(
			() => goal.decideGoalProposal({ sessionId: proposal.sessionId, decision: Decision.APPROVE, json: JSON.stringify({ answers: result }) }),
			(state, e) => {
				sending = state;
				error = e;
			},
			() => (sending = '')
		);
	}
</script>

<div class="flex h-full flex-col gap-3 overflow-auto rounded-md border bg-card p-3" role="region" aria-label="Interview">
	<p class="text-[length:var(--type-caption)] font-medium text-[var(--ds-warning)]">Waiting for you · interview {proposal.n}</p>
	{#each questions as q (q.id)}
		{@const a = answers[q.id]}
		{#if a}
			<fieldset class="flex flex-col gap-1 rounded-md border p-2" data-testid="question">
				<legend class="px-1 font-medium">{q.prompt}</legend>
				{#if q.description}<p class="text-[length:var(--type-control)] text-muted-foreground">{q.description}</p>{/if}
				{#each q.options ?? [] as o (o.id)}
					<label class="flex items-center gap-2 text-[length:var(--type-control)]">
						<input type={q.multiple ? 'checkbox' : 'radio'} name={q.id} checked={a.selected.includes(o.id)} onchange={() => toggle(q, o.id)} />
						{o.label}
						{#if q.recommended?.includes(o.id)}<span class="text-[length:var(--type-caption)] text-muted-foreground">recommended</span>{/if}
					</label>
				{/each}
				<label class="flex flex-col gap-1">
					<span class={fieldLabel}>Your own answer</span>
					<input class={input} bind:value={a.custom} />
				</label>
				<label class="flex flex-col gap-1">
					<span class={fieldLabel}>Note</span>
					<textarea class={textarea} rows="2" bind:value={a.note}></textarea>
				</label>
			</fieldset>
		{/if}
	{/each}
	{#if error}<p role="alert" class="text-[var(--ds-danger)]">{error}</p>{/if}
	<div class="flex gap-2">
		<button type="button" class={btn('primary')} disabled={sending === 'pending'} onclick={submit}>Send answers</button>
		{#if sending === 'pending'}<span class="self-center text-[length:var(--type-caption)] text-muted-foreground" role="status">Sending…</span>{/if}
	</div>
</div>
