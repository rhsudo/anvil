<!-- What a session proposes, filling the phone; once an issue is approved, its Save. The desktop's is SessionPanels. -->
<script lang="ts">
	import { resolve } from '$app/paths';
	import { phone, PhoneCard, press } from '@anvil/design-system';
	import type { Proposal } from '../../client/anvil/v1/issue_pb.ts';
	import { Approved } from './approved.svelte.ts';
	import { keyOf } from './drafts.svelte.ts';
	import PhoneFacts from './PhoneFacts.svelte';
	import PhoneInterview from './PhoneInterview.svelte';
	import PhoneReview from './PhoneReview.svelte';

	/** `proposal`: what waits, none once it is decided; `settled` says so. */
	let { id, proposal, settled = 'Decided: that proposal no longer waits for you.' }: { id: string; proposal?: Proposal; settled?: string } = $props();

	const approved = new Approved(() => id, () => !!proposal);
</script>

{#if proposal}
	{#key keyOf(proposal)}
		{#if proposal.kind === 'interview'}<PhoneInterview {proposal} />
		{:else if proposal.kind === 'facts'}<PhoneFacts {proposal} />
		{:else}<PhoneReview {proposal} onapproved={approved.show} />{/if}
	{/key}
{:else if approved.issue}
	<section class="p-4" aria-label="Approved issue">
		<PhoneCard>
			<h2 class="text-[17px] leading-[1.35] font-[650]">{approved.issue.title}</h2>
			<p class="mt-1 text-muted-foreground" data-testid="issue-progress">{approved.waits ? 'Approved, not saved yet.' : 'Saved in Anvil.'}</p>
			{#if approved.error}<p role="alert" class="mt-2 text-[14px] text-[var(--ds-danger)]">{approved.error}</p>{/if}
			<div class="mt-3 {phone.btns}">
				<a class={phone.btn()} href="{resolve('/local/issue')}?id={encodeURIComponent(approved.issue.id)}">Open the issue</a>
				{#if approved.waits}<button type="button" class={phone.btn('primary')} disabled={approved.busy} onclick={press(approved.save)}>Save</button>{/if}
			</div>
		</PhoneCard>
	</section>
{:else}
	<p class="p-4 font-sans text-[15px] text-muted-foreground" data-testid="proposal-decided">{settled}</p>
{/if}
