<!--
	A saved issue's state (goals/workflow-in-app): open, in progress, closed or parked, and the moves between them.
	Close… and Park… open the note each needs: evidence (a note, or the pull request's url), or a reason; Anvil refuses either without, and says why.
	The page shows the change when the server records it (WatchIssue), so nothing here is optimistic.
-->
<script lang="ts">
	import { btn, pill, press, type Tone } from '@anvil/design-system';
	import Editor from './Editor.svelte';
	import { IssueMoves } from './issue-page/moves.svelte.ts';
	import type { Issue } from '../client/anvil/v1/issue_pb.ts';

	let { issue }: { issue: Issue } = $props();

	const tones: Record<string, Tone> = { open: 'open', in_progress: 'info', closed: 'merged', parked: 'warn' };
	const moves = new IssueMoves(() => issue);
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
				<button type="button" class={moveBtn} disabled={moves.busy} onclick={press(() => moves.move('in_progress'))}>Start work</button>
			{/if}
			{#if issue.state === 'open' || issue.state === 'in_progress'}
				<button type="button" class={moveBtn} aria-pressed={moves.pending === 'closed'} disabled={moves.busy} onclick={() => (moves.pending = moves.pending === 'closed' ? '' : 'closed')}>Close…</button>
				<button type="button" class={moveBtn} aria-pressed={moves.pending === 'parked'} disabled={moves.busy} onclick={() => (moves.pending = moves.pending === 'parked' ? '' : 'parked')}>Park…</button>
			{:else}
				<button type="button" class={moveBtn} disabled={moves.busy} onclick={press(() => moves.move('open'))}>Reopen</button>
			{/if}
			</span>
		</div>
	</div>
	{#if moves.pending && (issue.state === 'open' || issue.state === 'in_progress')}
		<div class="grid grid-cols-[76px_minmax(0,1fr)] gap-x-3">
			<span class="{label} pt-2">{moves.pending === 'closed' ? 'Evidence' : 'Reason'}</span>
			<div class="flex flex-col gap-2">
				<Editor
					bind:value={moves.note}
					label="Evidence or reason"
					height={90}
					placeholder={moves.pending === 'closed' ? "What fixed it, or the pull request's url." : 'Why it waits.'}
					onsave={() => moves.note.trim() && moves.move(moves.pending)}
					oncancel={() => moves.cancel()}
				/>
				<div class="flex gap-2">
					<button type="button" class={btn()} disabled={moves.busy || !moves.note.trim()} onclick={press(() => moves.move(moves.pending))}>{moves.pending === 'closed' ? 'Close' : 'Park'}</button>
					<button type="button" class={btn('ghost')} onclick={() => moves.cancel()}>Cancel</button>
				</div>
			</div>
		</div>
	{/if}
	{#if moves.error}<p role="alert" class="m-0 pl-[88px] text-[var(--ds-danger)]">{moves.error}</p>{/if}
</div>
