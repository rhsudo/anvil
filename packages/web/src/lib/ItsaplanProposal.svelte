<!--
	A write to itsaplan an agent asked for (propose_itsaplan): what Anvil would write, then the reader's decision.
	Approve: Anvil makes it (itsaplan's refusal shows here and the request keeps waiting). Deny: nothing is written and
	the agent gets the feedback.
-->
<script lang="ts">
	import { btn } from '@anvil/design-system';
	import { itsaplan } from './api.ts';
	import NoteField from './NoteField.svelte';
	import { reason } from './itsaplan.svelte.ts';
	import { Decision, type Proposal } from '../client/anvil/v1/issue_pb.ts';

	let { proposal }: { proposal: Proposal } = $props();
	let feedback = $state('');
	let sending = $state(false);
	let error = $state('');

	async function decide(decision: Decision) {
		sending = true;
		error = '';
		try {
			await itsaplan.decideItsaplanProposal({ sessionId: proposal.sessionId, decision, feedback });
		} catch (e) {
			error = reason(e);
		} finally {
			sending = false;
		}
	}
</script>

<div class="flex h-full flex-col overflow-hidden rounded-md border bg-card" role="region" aria-label="Write to itsaplan">
	<div class="flex min-h-0 flex-1 flex-col gap-3 overflow-auto p-3">
		<p class="m-0 text-[length:var(--type-caption)] font-medium text-[var(--ds-warning)]">Waiting for you · a write to itsaplan</p>
		<h2 class="m-0 text-lg font-semibold" data-testid="proposal-title">{proposal.title}</h2>
		<div class="anvil-markdown" data-testid="proposal-body">
			<!-- eslint-disable-next-line svelte/no-at-html-tags -- rendered and sanitized on the server (anvil_core::markdown) -->
			{@html proposal.bodyHtml}
		</div>
	</div>
	<footer class="flex flex-col gap-2 border-t border-border bg-card p-3">
		<NoteField bind:value={feedback} label="Feedback" placeholder="For the agent: why not, or what to do next." />
		{#if error}<p role="alert" class="m-0 text-[var(--ds-danger)]">{error}</p>{/if}
		<div class="flex flex-wrap gap-2">
			<button type="button" class={btn('primary')} disabled={sending} onclick={() => decide(feedback.trim() ? Decision.APPROVE_WITH_FEEDBACK : Decision.APPROVE)}>Approve</button>
			<button type="button" class={btn()} disabled={sending || !feedback.trim()} onclick={() => decide(Decision.DENY)}>Deny with feedback</button>
			{#if sending}<span class="self-center text-[length:var(--type-caption)] text-muted-foreground" role="status">Writing…</span>{/if}
		</div>
	</footer>
</div>
