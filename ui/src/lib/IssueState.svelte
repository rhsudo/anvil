<!--
	A saved issue's state (goals/workflow-in-app): open, in progress, closed or parked, and the moves between them.
	Close needs evidence (a note, or the pull request's url), Park a reason; Anvil refuses either without, and says why.
	The page shows the change when the server records it (WatchIssue), so nothing here is optimistic.
-->
<script lang="ts">
	import { ConnectError } from '@connectrpc/connect';
	import { issue as issues } from './api.ts';
	import { btn, pill, textarea, type Tone } from '@anvil/design-system';
	import type { Issue } from '../client/anvil/v1/issue_pb.ts';

	let { issue }: { issue: Issue } = $props();

	const tones: Record<string, Tone> = { open: 'open', in_progress: 'info', closed: 'merged', parked: 'warn' };
	let note = $state('');
	let busy = $state(false);
	let error = $state('');

	async function move(state: string) {
		busy = true;
		error = '';
		const text = note.trim();
		// A url is the pull request that fixed it; anything else is a note.
		const evidence = state === 'closed' ? { evidenceKind: /^https?:\/\//.test(text) ? 'pr' : 'note', evidence: text } : {};
		try {
			await issues.setIssueState({ id: issue.id, state, reason: state === 'parked' ? text : '', ...evidence });
			note = '';
		} catch (e) {
			error = ConnectError.from(e).rawMessage;
		} finally {
			busy = false;
		}
	}
</script>

<div class="flex flex-col gap-2" role="group" aria-label="Issue state">
	<div class="flex flex-wrap items-center gap-2">
		<span class={pill(tones[issue.state])} data-testid="issue-state">{issue.state.replaceAll('_', ' ')}</span>
		{#if issue.state === 'open'}
			<button type="button" class={btn()} disabled={busy} onclick={() => move('in_progress')}>Start work</button>
		{/if}
		{#if issue.state === 'open' || issue.state === 'in_progress'}
			<button type="button" class={btn()} disabled={busy || !note.trim()} title="Needs evidence below" onclick={() => move('closed')}>Close</button>
			<button type="button" class={btn()} disabled={busy || !note.trim()} title="Needs a reason below" onclick={() => move('parked')}>Park</button>
		{:else}
			<button type="button" class={btn()} disabled={busy} onclick={() => move('open')}>Reopen</button>
		{/if}
	</div>
	{#if issue.state === 'open' || issue.state === 'in_progress'}
		<textarea class="{textarea} min-h-12" aria-label="Evidence or reason" placeholder="To close: what fixed it, or the pull request's url. To park: why." bind:value={note}></textarea>
	{/if}
	{#if error}<p role="alert" class="text-[var(--ds-danger)]">{error}</p>{/if}
</div>
