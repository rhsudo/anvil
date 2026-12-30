<!-- An interview on a phone: one question at a time, then every answer on one page, with Send. Its behaviour is
     interview.svelte.ts's. -->
<script lang="ts">
	import { phone, PhoneCard, PhoneRow, PhoneTextField, press } from '@anvil/design-system';
	import type { Proposal } from '../../client/anvil/v1/issue_pb.ts';
	import { TALK_HINT } from '../board.ts';
	import { Interview } from './interview.svelte.ts';

	let { proposal }: { proposal: Proposal } = $props();

	// One per proposal: PhoneProposal draws a newer one anew.
	// svelte-ignore state_referenced_locally
	const form = new Interview(proposal);
	const { questions, draft } = form;

	const at = $derived(questions.findIndex((q) => q.id === draft.active));
	const quiet = 'text-[14px] text-muted-foreground';
</script>

<div class="flex h-full flex-col font-sans text-[15px] leading-[1.5]" role="region" aria-label="Interview">
	{#if questions[at]}
		{@const q = questions[at]}
		{@const a = form.answer(q)}
		{#key q.id}
			<div class="min-h-0 flex-1 overflow-y-auto">
				<div class="flex items-center justify-between px-4 pt-3">
					<span class={phone.heading}>Question {at + 1} of {questions.length}</span>
					<button type="button" class={phone.btn('default', true)} onclick={() => (draft.active = '')}>All answers</button>
				</div>
				<div class="flex flex-col gap-2 px-4 py-3">
					<h2 class="text-[17px] leading-[1.35] font-[650]">{q.prompt}</h2>
					{#if q.reason}<p class="text-[14px] text-[var(--ds-warning)]" data-testid="reason">Why ask: {q.reason}</p>{/if}
					{#if q.description}<p class={quiet}>{q.description}</p>{/if}
				</div>
				{#if q.recommended?.length && !form.answered(q)}
					<div class="px-4 pb-3" data-testid="recommendation">
						<PhoneCard>
							<div class="flex items-center gap-3">
								<div class={phone.rowText}>
									<p class="text-[13px] font-[550] text-[var(--ds-success)]">Recommended</p>
									<p>{form.recommendation(q)}</p>
								</div>
								<button type="button" class={phone.btn('default', true)} onclick={() => form.use(q)}>Use</button>
							</div>
						</PhoneCard>
					</div>
				{/if}
				<div class="border-t border-border" role={q.multiple ? 'group' : 'radiogroup'} aria-label={q.prompt}>
					{#each q.options ?? [] as o (o.id)}
						{@const on = a.selected.includes(o.id)}
						<button type="button" role={q.multiple ? 'checkbox' : 'radio'} aria-checked={on} class={phone.row(true)} onclick={() => form.toggle(q, o.id)}>
							<span aria-hidden="true" class="grid size-5 flex-none place-items-center text-[12px] {q.multiple ? 'rounded-sm' : 'rounded-full'} {on ? 'bg-primary text-primary-foreground' : 'border-[1.5px] border-input'}">{on ? '✓' : ''}</span>
							<span class={phone.rowText}>
								<span class="block font-[550]">{o.label}</span>
								{#if o.description}<span class="block text-[13px] text-muted-foreground">{o.description}</span>{/if}
							</span>
							{#if q.recommended?.includes(o.id)}<span class="flex-none text-[13px] text-muted-foreground">recommended</span>{/if}
						</button>
					{/each}
				</div>
				<PhoneTextField label="Your own answer" multiline bind:value={() => a.custom, (text) => form.other(q, text)} />
				<PhoneTextField label="Note" help="Context, limits or questions for the agent." multiline bind:value={a.note} />
			</div>
		{/key}
		<div class="{phone.foot} {phone.btns}">
			{#if at > 0}<button type="button" class={phone.btn()} onclick={() => (draft.active = questions[at - 1].id)}>Previous</button>{/if}
			{#if form.answered(q)}
				<button type="button" class={phone.btn('primary')} onclick={() => form.next(q)}>Next</button>
			{:else}
				<button type="button" class={phone.btn()} onclick={() => form.skip(q)}>{a.note.trim() ? 'Skip with note' : 'Skip'}</button>
			{/if}
		</div>
	{:else}
		<div class="min-h-0 flex-1 overflow-y-auto">
			<div class={phone.caption}>
				<h2 class={phone.heading}>Your answers</h2>
				<span class={phone.heading} data-testid="answered">{form.done}/{questions.length} answered</span>
			</div>
			{#each questions as q (q.id)}
				<PhoneRow title={q.prompt} sub={form.inShort(q) || 'Not answered'} onclick={() => (draft.active = q.id)} />
			{/each}
			<PhoneTextField label="Overall note" help="Anything about the interview as a whole." multiline bind:value={draft.overall} />
			<p class="px-4 py-3 {quiet}">Talk it through: {TALK_HINT}</p>
		</div>
		<div class={phone.foot}>
			{#if form.error}<p role="alert" class="pb-2.5 text-[14px] text-[var(--ds-danger)]">{form.error}</p>{/if}
			{#if form.done < questions.length}<p class="pb-2.5 {quiet}">Unanswered ones go as skipped.</p>{/if}
			<div class={phone.btns}>
				<button type="button" class={phone.btn()} disabled={form.busy} onclick={press(form.talk)}>Talk it through</button>
				<button type="button" class={phone.btn('primary')} disabled={form.busy} onclick={press(form.send)}>Send answers</button>
			</div>
		</div>
	{/if}
</div>
