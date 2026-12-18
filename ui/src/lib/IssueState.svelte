<!--
	A saved issue's state (goals/workflow-in-app): open, in progress, closed or parked, and the moves between them.
	Close… and Park… open the note each needs: evidence (a note, or the pull request's url), or a reason; Anvil refuses either without, and says why.
	The page shows the change when the server records it (WatchIssue), so nothing here is optimistic.
-->
<script lang="ts">
	import { ConnectError } from '@connectrpc/connect';
	import { issue as issues } from './api.ts';
	import { btn, pill, type Tone } from '@anvil/design-system';
	import Editor from './Editor.svelte';
	import type { Issue } from '../client/anvil/v1/issue_pb.ts';

	let { issue }: { issue: Issue } = $props();

	const tones: Record<string, Tone> = { open: 'open', in_progress: 'info', closed: 'merged', parked: 'warn' };
	let note = $state('');
	/** Close or Park, once picked: the note it needs shows only then. */
	let pending = $state<'closed' | 'parked' | ''>('');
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
			pending = '';
		} catch (e) {
			error = ConnectError.from(e).rawMessage;
		} finally {
			busy = false;
		}
	}
	const row = 'grid min-h-8 grid-cols-[76px_minmax(0,1fr)] items-center gap-x-3';
	/** The moves: quiet text buttons beside the state, not boxes. */
	const moveBtn = `${btn('ghost')} h-7 px-2.5`;
	const label = 'text-[13px] text-muted-foreground';
</script>

<div class="flex flex-col gap-2.5" role="group" aria-label="Issue state">
	<div class="{row} items-start">
		<span class="{label} leading-8">State</span>
		<div class="flex flex-wrap items-center gap-1">
			<span class="{pill(tones[issue.state])} my-1 mr-1" data-testid="issue-state">{issue.state.replaceAll('_', ' ')}</span>
			<!-- The moves on a line of their own under the state, aligned with it. -->
			<span class="flex basis-full flex-wrap gap-1.5 pt-1">
			{#if issue.state === 'open'}
				<button type="button" class={moveBtn} disabled={busy} onclick={() => move('in_progress')}>Start work</button>
			{/if}
			{#if issue.state === 'open' || issue.state === 'in_progress'}
				<button type="button" class={moveBtn} aria-pressed={pending === 'closed'} disabled={busy} onclick={() => (pending = pending === 'closed' ? '' : 'closed')}>Close…</button>
				<button type="button" class={moveBtn} aria-pressed={pending === 'parked'} disabled={busy} onclick={() => (pending = pending === 'parked' ? '' : 'parked')}>Park…</button>
			{:else}
				<button type="button" class={moveBtn} disabled={busy} onclick={() => move('open')}>Reopen</button>
			{/if}
			</span>
		</div>
	</div>
	{#if pending && (issue.state === 'open' || issue.state === 'in_progress')}
		<div class="grid grid-cols-[76px_minmax(0,1fr)] gap-x-3">
			<span class="{label} pt-2">{pending === 'closed' ? 'Evidence' : 'Reason'}</span>
			<div class="flex flex-col gap-2">
				<Editor
					bind:value={note}
					label="Evidence or reason"
					height={90}
					placeholder={pending === 'closed' ? "What fixed it, or the pull request's url." : 'Why it waits.'}
					onsave={() => note.trim() && move(pending)}
					oncancel={() => ((pending = ''), (note = ''))}
				/>
				<div class="flex gap-2">
					<button type="button" class={btn()} disabled={busy || !note.trim()} onclick={() => move(pending)}>{pending === 'closed' ? 'Close' : 'Park'}</button>
					<button type="button" class={btn('ghost')} onclick={() => ((pending = ''), (note = ''))}>Cancel</button>
				</div>
			</div>
		</div>
	{/if}
	{#if error}<p role="alert" class="m-0 pl-[88px] text-[var(--ds-danger)]">{error}</p>{/if}
</div>
