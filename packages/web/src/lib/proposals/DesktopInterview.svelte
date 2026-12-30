<!--
	A goal setup's interview (goals/group-sessions) on a computer: the agent's questions beside the terminal, after Plannotator's
	goal interview (packages/ui/components/goal-setup/GoalSetupSurface.tsx). One question open at a time; a folded one
	shows its answer in a line. Nothing is preselected: the agent's recommendation sits above the options with Use,
	which fills it in. "Other…" is an answer of your own; a note opens on request, and Skip sends the question unanswered
	(with the note, if any). Send answers replies to the agent's `propose_interview` call; Talk it through sends what is
	filled in as drafts and moves the talk to the terminal.
-->
<script lang="ts">
	import { btn, press } from '@anvil/design-system';
	import type { Proposal } from '../../client/anvil/v1/issue_pb.ts';
	import { TALK_HINT } from '../board.ts';
	import NoteField from '../NoteField.svelte';
	import { Interview } from './interview.svelte.ts';

	let { proposal }: { proposal: Proposal } = $props();

	// One per proposal: SessionPanels draws a newer one anew.
	// svelte-ignore state_referenced_locally
	const form = new Interview(proposal);
	const { questions, draft } = form;

	const mark = 'flex size-3.5 flex-none items-center justify-center';
</script>

<div class="flex h-full flex-col overflow-auto rounded-md border bg-card" role="region" aria-label="Interview">
	<header class="flex items-baseline justify-between gap-3 px-3 pt-3 pb-2">
		<p class="m-0 text-[length:var(--type-caption)] font-medium text-[var(--ds-warning)]">Waiting for you · interview {proposal.n}</p>
		<span class="font-mono text-[11px] text-muted-foreground" data-testid="answered">{form.done}/{questions.length} answered</span>
	</header>
	{#each questions as q (q.id)}
		{@const a = form.answer(q)}
		{@const open = draft.active === q.id}
		{@const complete = form.answered(q)}
		{@const skipped = form.skipped(q)}
		<section class="border-t border-border/60 {open ? 'bg-background/40' : ''}" data-testid="question" aria-label={q.prompt}>
			<button type="button" class="flex w-full items-center gap-2.5 px-3 py-2 text-left hover:bg-muted/30" aria-expanded={open} onclick={() => (draft.active = open ? '' : q.id)}>
				<span
					aria-hidden="true"
					class="flex size-[18px] shrink-0 items-center justify-center rounded-full text-[10px] font-bold {complete
						? 'bg-[var(--ds-success)] text-background'
						: skipped
							? 'bg-[var(--ds-warning)] text-background'
							: 'border-[1.5px] border-muted-foreground/30'}">{complete || skipped ? '✓' : ''}</span
				>
				<span class="min-w-0 flex-1">
					<span class="block text-[13.5px] leading-snug font-medium">{q.prompt}</span>
					{#if !open && (complete || skipped)}
						<span class="mt-0.5 block truncate text-[12px] leading-snug {skipped ? 'text-[var(--ds-warning)]' : 'text-muted-foreground'}"
							>{form.inShort(q)}</span
						>
					{/if}
				</span>
				<svg class="size-3.5 shrink-0 text-muted-foreground {open ? 'rotate-180' : ''}" viewBox="0 0 16 16" fill="none" stroke="currentColor" stroke-width="1.5" aria-hidden="true"><path d="m4 6 4 4 4-4" /></svg>
			</button>
			{#if open}
				<div class="px-3 pt-1 pb-3">
					{#if q.reason}<p class="m-0 mb-2.5 text-[12.5px] leading-snug text-[var(--ds-warning)]" data-testid="reason">Why ask: {q.reason}</p>{/if}
					{#if q.description}<p class="m-0 mb-2.5 text-[12.5px] leading-snug text-muted-foreground">{q.description}</p>{/if}
					{#if q.recommended?.length && !complete}
						<div class="mb-2.5 flex items-start gap-2.5 rounded-md bg-muted/40 px-3 py-2" data-testid="recommendation">
							<div class="min-w-0 flex-1">
								<span class="text-[12px] font-medium text-[var(--ds-success)]">Recommended</span>
								<p class="m-0 mt-1 text-[13px] leading-relaxed text-muted-foreground">{form.recommendation(q)}</p>
							</div>
							<button type="button" class="mt-0.5 shrink-0 rounded-md bg-primary/15 px-2.5 py-1 text-[12px] font-medium text-primary hover:bg-primary/25" onclick={() => form.use(q)}>Use</button>
						</div>
					{/if}
					<div class="mb-2.5 flex flex-col gap-0.5" role={q.multiple ? 'group' : 'radiogroup'} aria-label={q.prompt}>
						{#each q.options ?? [] as o (o.id)}
							{@const on = a.selected.includes(o.id)}
							<button
								type="button"
								role={q.multiple ? 'checkbox' : 'radio'}
								aria-checked={on}
								class="flex w-full items-center gap-2.5 rounded-md px-2.5 py-1.5 text-left {on ? 'bg-primary/10 text-foreground' : 'text-foreground/85 hover:bg-muted/30'}"
								onclick={() => form.toggle(q, o.id)}
							>
								<span class="{mark} {q.multiple ? 'rounded-sm' : 'rounded-full'} {on ? 'bg-primary text-[9px] text-primary-foreground' : 'border-[1.5px] border-muted-foreground/35'}">{on ? '✓' : ''}</span>
								<span class="min-w-0 flex-1 text-[13px] leading-snug"
									><span class="font-medium">{o.label}</span>{#if o.description}<span class="text-muted-foreground"> — {o.description}</span>{/if}</span
								>
								{#if q.recommended?.includes(o.id)}<span class="shrink-0 text-[11px] text-muted-foreground">recommended</span>{/if}
							</button>
						{/each}
						<label class="flex w-full items-center gap-2.5 rounded-md px-2.5 py-1.5 {a.custom.trim() ? 'bg-primary/10' : 'hover:bg-muted/30'}">
							<span class="{mark} {q.multiple ? 'rounded-sm' : 'rounded-full'} text-[9px] {a.custom.trim() ? 'bg-primary text-primary-foreground' : 'border-[1.5px] border-muted-foreground/35 text-muted-foreground'}"
								>{a.custom.trim() ? '✓' : '+'}</span
							>
							<input
								class="min-w-0 flex-1 bg-transparent text-[13px] leading-snug text-foreground outline-none placeholder:text-muted-foreground/60"
								aria-label="Other"
								placeholder="Other…"
								value={a.custom}
								oninput={(e) => form.other(q, e.currentTarget.value)}
							/>
						</label>
					</div>
					<NoteField bind:value={a.note} label="Note" placeholder="Add context, constraints, or questions for the agent" />
					<div class="mt-1 flex items-center gap-1">
						<button type="button" class={btn('ghost')} onclick={() => form.skip(q)}>{a.note.trim() ? 'Skip with note' : 'Skip'} ›</button>
						{#if complete}<button type="button" class="{btn('ghost')} ml-auto" onclick={() => form.next(q)}>Next ›</button>{/if}
					</div>
				</div>
			{/if}
		</section>
	{/each}
	<footer class="mt-auto flex flex-col gap-2 border-t border-border/60 px-3 py-3">
		{#if form.error}<p role="alert" class="m-0 text-[var(--ds-danger)]">{form.error}</p>{/if}
		<NoteField bind:value={draft.overall} label="Overall note" placeholder="Anything about the interview as a whole" />
		<div class="flex flex-wrap items-center gap-2">
			<button type="button" class={btn('primary')} disabled={form.busy} onclick={press(form.send)}>Send answers</button>
			<button type="button" class={btn()} disabled={form.busy} title={TALK_HINT} onclick={press(form.talk)}>Talk it through</button>
			{#if form.busy}<span class="text-[length:var(--type-caption)] text-muted-foreground" role="status">Sending…</span>{/if}
			{#if form.done < questions.length && !form.busy}<span class="text-[length:var(--type-caption)] text-muted-foreground">Unanswered ones go as skipped.</span>{/if}
		</div>
	</footer>
</div>
