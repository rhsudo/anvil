<!-- A goal's facts on a phone: a card each, with Accept; the rest is in the fact's sheet. Its behaviour is
     facts.svelte.ts's. -->
<script lang="ts">
	import { Icon, phone, PhoneCard, PhoneSheet, PhoneSwitch, PhoneTextField, press } from '@anvil/design-system';
	import type { Proposal } from '../../client/anvil/v1/issue_pb.ts';
	import { TALK_HINT } from '../board.ts';
	import { Facts } from './facts.svelte.ts';

	let { proposal }: { proposal: Proposal } = $props();

	// One per proposal: PhoneProposal draws a newer one anew.
	// svelte-ignore state_referenced_locally
	const form = new Facts(proposal);
	const { draft } = form;

	/** The fact whose sheet is open. */
	const open = $derived(draft.items.find((f) => f.editing));
	const quiet = 'text-[14px] text-muted-foreground';
</script>

<div class="flex h-full flex-col font-sans text-[15px] leading-[1.5]" role="region" aria-label="Facts">
	<div class="min-h-0 flex-1 overflow-y-auto">
		<div class="flex items-center justify-between px-4 pt-3 pb-1">
			<span class={phone.heading} data-testid="accepted">{form.accepted}/{form.live.length} accepted</span>
			<button type="button" class={phone.btn('default', true)} disabled={!form.live.length} onclick={form.acceptAll}>Accept all</button>
		</div>
		<ul class="flex flex-col gap-3 px-4 py-2">
			{#each form.live as f (f.id)}
				<li data-testid="fact">
					<PhoneCard>
						<p class="[overflow-wrap:anywhere]"><span class="mr-1 font-mono text-[13px] text-muted-foreground">{f.id}</span>{f.text}</p>
						{#if f.test}<p class="mt-1 font-mono text-[12px] [overflow-wrap:anywhere] text-muted-foreground" data-testid="fact-test">{f.test}</p>{/if}
						{#if f.comment.trim()}<p class="mt-2 border-l-2 border-primary pl-2.5 text-[14px] [overflow-wrap:anywhere] whitespace-pre-wrap">{f.comment}</p>{/if}
						{#if f.automated || f.mark}
							<p class="mt-2 flex gap-2">
								{#if f.automated}<span class={phone.tag()}>auto-verify</span>{/if}
								{#if f.mark}<span class={phone.tag()}>{f.mark}</span>{/if}
							</p>
						{/if}
						<div class="mt-3 {phone.btns}">
							<button type="button" class={phone.btn()} aria-label="Change fact {f.id}" onclick={() => form.edit(f)}>Change</button>
							<button type="button" class={phone.btn(f.accepted ? 'primary' : 'default')} aria-pressed={f.accepted} aria-label="Accept fact {f.id}" onclick={() => (f.accepted = !f.accepted)}>
								{#if f.accepted}<Icon name="check" size={18} />Accepted{:else}Accept{/if}
							</button>
						</div>
					</PhoneCard>
				</li>
			{:else}
				<li class="py-6 text-center text-muted-foreground">All facts have been removed.</li>
			{/each}
		</ul>
		{#if form.removed.length}
			<section aria-label="Removed facts">
				<h2 class="px-4 pt-4 pb-1 {phone.heading}">{form.removed.length} removed</h2>
				<ul>
					{#each form.removed as f (f.id)}
						<li class={phone.row(true)} data-testid="removed-fact">
							<span class="{phone.rowText} text-[14px] text-muted-foreground line-through">{f.id}. {f.text}</span>
							<button type="button" class={phone.btn('default', true)} aria-label="Restore fact {f.id}" onclick={() => (f.removed = false)}>Restore</button>
						</li>
					{/each}
				</ul>
			</section>
		{/if}
		<PhoneTextField label="Overall note" help="Anything about the facts as a whole." multiline bind:value={draft.overall} />
		<p class="px-4 py-3 {quiet}">Talk it through: {TALK_HINT}</p>
	</div>
	<div class={phone.foot}>
		{#if form.error}<p role="alert" class="pb-2.5 text-[14px] text-[var(--ds-danger)]">{form.error}</p>{/if}
		<p class="pb-2.5 {quiet}" data-testid="outcome">{form.outcome}</p>
		<!-- Three buttons don't fit a row: accepting with feedback has its own. -->
		{#if form.remarked}<button type="button" class="mb-2.5 w-full {phone.btn('primary')}" disabled={form.busy} onclick={press(form.accept)}>Accept with feedback</button>{/if}
		<div class={phone.btns}>
			<button type="button" class={phone.btn()} disabled={form.busy} onclick={press(form.talk)}>Talk it through</button>
			{#if form.revise || form.remarked}
				<button type="button" class={phone.btn(form.revise ? 'primary' : 'default')} disabled={form.busy} onclick={press(form.sendBack)}>Send for revision</button>
			{:else}
				<button type="button" class={phone.btn('primary')} disabled={form.busy} onclick={press(form.accept)}>Accept facts</button>
			{/if}
		</div>
	</div>
</div>

<!-- Closing it, by any way, keeps what was typed. -->
<PhoneSheet title="Fact {open?.id ?? ''}" flush bind:open={() => !!open, (to) => !to && open && form.keep(open)}>
	{#if open}
		<PhoneTextField label="The fact" multiline bind:value={open.draft} />
		<PhoneTextField label="Comment" help="For the agent. With every fact decided, accept them with it or send them back." multiline bind:value={open.comment} />
		<PhoneSwitch label="Auto-verify" help="A command checks it: the plan must give it a real test." bind:checked={open.automated} />
		<div class="px-4 pt-3 {phone.btns}">
			<button type="button" class={phone.btn('danger')} onclick={() => form.remove(open)}>Remove</button>
			<button type="button" class={phone.btn('primary')} onclick={() => form.keep(open)}>Done</button>
		</div>
	{/if}
</PhoneSheet>
