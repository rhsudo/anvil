<!-- A plan, an issue or a corrected verify on a phone: read it, tap a part to comment on it, then decide. Its behaviour is
     review.svelte.ts's. -->
<script lang="ts">
	import { phone, PhoneRow, PhoneSelect, PhoneSheet, PhoneTextField, press } from '@anvil/design-system';
	import type { Proposal } from '../../client/anvil/v1/issue_pb.ts';
	import { TALK_HINT } from '../board.ts';
	import Challenges from '../Challenges.svelte';
	import { fences } from '../diagrams/fences.ts';
	import { PRS } from '../goalPrs.ts';
	import { blockQuote, highlight } from './quote.ts';
	import { Review } from './review.svelte.ts';

	let { proposal, onapproved }: { proposal: Proposal; onapproved?: (issueId: string) => void } = $props();

	// One per proposal: PhoneProposal draws a newer one anew.
	// svelte-ignore state_referenced_locally
	const form = new Review(proposal, onapproved);
	const { draft, groups, council, noun } = form;

	let body = $state<HTMLDivElement>();
	/** Approve asks first: there are comments. */
	let asking = $state(false);
	const n = $derived(form.all.length);
	const quiet = 'text-[14px] text-muted-foreground';

	function tapped(e: MouseEvent) {
		const on = e.target as HTMLElement;
		// A link, a button and an open diagram have a tap of their own, and a held press selects text.
		if (!body || on.closest('a, button, summary, dialog') || !getSelection()?.isCollapsed) return;
		const diagram = on.closest('[data-diagram]');
		if (diagram) return diagram.querySelector<HTMLElement>('[aria-label="Expand diagram"]')?.click();
		const quote = blockQuote(body, on);
		if (quote) form.write(quote);
	}

	$effect(() => highlight(body, draft.annotations));

	async function approve() {
		if (n) asking = true;
		else await form.approve();
	}
	const decided = (decide: () => Promise<unknown>) =>
		press(async () => {
			await decide();
			asking = false;
		});
</script>

<div class="flex h-full flex-col font-sans text-[15px] leading-[1.5]" role="region" aria-label="Proposed {noun}">
	<div class="min-h-0 flex-1 overflow-y-auto">
		<div class="px-4 py-3">
			<p class={quiet}>Tap any part to comment on it.</p>
			<h2 class="mt-2 text-[19px] leading-[1.3] font-[650]" data-testid="proposal-title">{proposal.title}</h2>
			<!-- A finger on a diagram still scrolls the page; a tap opens it at full size. Its buttons are the desktop's, made as big as the phone's. -->
			<div
				bind:this={body}
				{@attach fences}
				onclick={tapped}
				role="presentation"
				class="anvil-markdown mt-3 [&_button]:min-h-11 [&_button]:min-w-11 [&_summary]:leading-[44px] [&_[data-mode=preview]_[role=group]]:touch-auto! [&_table]:block [&_table]:overflow-x-auto"
				data-testid="proposal-body"
			>
				<!-- eslint-disable-next-line svelte/no-at-html-tags -- rendered and sanitized on the server (anvil_core::markdown) -->
				{@html proposal.bodyHtml}
			</div>
		</div>

		{#if draft.annotations.length}
			<section aria-label="Comments">
				<h2 class="px-4 pt-3 pb-2 {phone.heading}">Your comments</h2>
				{#each draft.annotations as a (a.id)}
					<PhoneRow title={a.text || 'No words yet'} sub="On “{a.originalText}”" onclick={() => form.rewrite(a)} />
				{/each}
			</section>
		{/if}
		<PhoneTextField label="Overall comment" help="Anything about the {noun} as a whole." multiline bind:value={draft.overall} />

		{#if council}
			<section class="flex flex-col gap-2 px-4 pt-4" aria-label="Plan council">
				<h2 class={phone.heading}>Plan council</h2>
				{#if !council.reported}<p class="text-[var(--ds-warning)]">The council did not report.</p>
				{:else if !council.challenges.length}<p class="text-muted-foreground">No challenges.</p>{/if}
				<Challenges challenges={council.challenges} />
			</section>
		{/if}
		{#if groups.length}
			<section class="flex flex-col gap-3 px-4 py-4" aria-label="Parsed groups">
				<h2 class={phone.heading}>As Anvil reads it: {groups.length} {groups.length === 1 ? 'group' : 'groups'}</h2>
				{#each groups as g (g.n)}
					<div>
						<h3 class="font-[550]">Group {g.n}: {g.title}</h3>
						<p class="text-[13px] text-muted-foreground">Facts {g.facts.join(', ')}</p>
						<ul class="mt-1 flex list-disc flex-col gap-1 pl-5 text-[14px]">
							{#each g.steps as step (step.id)}
								<li class="[overflow-wrap:anywhere]">{step.id} {step.text} <span class="text-muted-foreground">— {step.verify || 'manual'}</span></li>
							{/each}
						</ul>
					</div>
				{/each}
			</section>
		{/if}
		{#if groups.length > 1}
			<PhoneSelect label="Pull requests" options={PRS.map((p) => ({ value: p.id, label: p.label }))} bind:value={() => String(draft.prs), (to) => (draft.prs = Number(to))} />
			<p class="px-4 py-3 text-[14px] {form.prsHelp.warn ? 'text-[var(--ds-warning)]' : 'text-muted-foreground'}">{form.prsHelp.text}</p>
		{/if}
		{#if proposal.kind === 'plan'}
			<div class="flex flex-col gap-2.5 border-t border-border px-4 py-3">
				<p class={quiet}>{TALK_HINT}</p>
				<button type="button" class={phone.btn()} disabled={form.busy} onclick={press(form.talk)}>Talk it through</button>
			</div>
		{/if}
	</div>
	<div class={phone.foot}>
		{#if form.error}<p role="alert" class="pb-2.5 text-[14px] text-[var(--ds-danger)]">{form.error}</p>{/if}
		<div class={phone.btns}>
			<button type="button" class={phone.btn(n ? 'primary' : 'default')} disabled={form.busy || !n} onclick={press(form.deny)}>Ask for changes{n ? ` (${n})` : ''}</button>
			<button type="button" class={phone.btn(n ? 'default' : 'primary')} disabled={form.busy} onclick={press(approve)}>Approve</button>
		</div>
	</div>
</div>

<!-- Closing it, by any way, keeps what was typed. -->
<PhoneSheet title="Comment on this part" bind:open={() => !!draft.writing, (to) => !to && form.keep()}>
	{#if draft.writing}
		<p class="line-clamp-4 border-l-2 border-border pl-3 text-[14px] [overflow-wrap:anywhere] text-muted-foreground" data-testid="quote">{draft.writing.text}</p>
		<div class="-mx-4"><PhoneTextField label="Comment" placeholder="What should change?" multiline bind:value={draft.writing.comment} /></div>
		<div class="pt-3 {phone.btns}">
			{#if draft.writing.id}<button type="button" class={phone.btn('danger')} onclick={form.unwrite}>Delete</button>{/if}
			<button type="button" class={phone.btn('primary')} disabled={!draft.writing.comment.trim()} onclick={form.keep}>Save comment</button>
		</div>
	{/if}
</PhoneSheet>

<PhoneSheet title="Approve with {n} {n === 1 ? 'comment' : 'comments'}?" bind:open={asking}>
	<div class="flex flex-col gap-2.5">
		<p>Your {n === 1 ? 'comment goes' : 'comments go'} along as advice. To have {n === 1 ? 'it' : 'them'} acted on first, ask for changes instead.</p>
		<button type="button" class={phone.btn('primary')} onclick={decided(form.approveWithFeedback)}>Approve with {n === 1 ? 'the comment' : 'the comments'}</button>
		<button type="button" class={phone.btn()} onclick={decided(form.deny)}>Ask for changes instead</button>
		<button type="button" class={phone.btn()} onclick={decided(form.approve)}>Approve without {n === 1 ? 'it' : 'them'}</button>
	</div>
</PhoneSheet>
