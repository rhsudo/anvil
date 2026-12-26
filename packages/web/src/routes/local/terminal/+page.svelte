<!--
	One terminal session at full width (agent terminals): opened from the session list or expanded from a review's
	panel. Back to the review returns to that panel with the same session. An ended one shows its last screen, and an
	agent's conversation can be resumed from here. A New issue session has Pause/Resume, Restart, Cancel and Close (once
	its issue is approved; Close saves it) instead of Stop, and restarts by itself when its CLI exits. A goal setup session
	shows its interview, facts or plan beside the terminal; Close (once the plan is approved) stores the goal. A group
	session shows its group's steps beside the terminal, live, and what its finish_group runs (the touched tests, the
	review) with Stop; a passing finish_group closes the group itself, and Close is there when that close refused.
-->
<script lang="ts">
	import Title from '#lib/Title.svelte';
	import { page } from '$app/state';
	import { resolve } from '$app/paths';
	import { goal, terminal } from '#lib/api.ts';
	import CancelSession from '#lib/CancelSession.svelte';
	import Terminal from '#lib/Terminal.svelte';
	import StartGoal from '#lib/StartGoal.svelte';
	import SessionPanels from '#lib/SessionPanels.svelte';
	import { isLive, stateLabel } from '#lib/consoleLayout.ts';
	import { sessionName, sessionPlace, sessions, showInDock } from '#lib/terminals.svelte.ts';
	import { stallLabel } from '#lib/stall.ts';
	import { btn, Checkbox, EmptyState, Toolbar } from '@anvil/design-system';
	import { assistant, mode } from '#lib/mode.svelte.ts';
	import { Mode } from '../../../client/anvil/v1/settings_pb.ts';
	import { ConnectError } from '@connectrpc/connect';

	const id = $derived(page.url.searchParams.get('id') ?? '');
	// Quiet mode hides a Claude Code or pi session (kept, and back in Assistant mode); a shell shows as ever.
	const hidden = $derived(!assistant() && sessions.list.some((x) => x.id === id && x.kind !== 'shell'));
	const s = $derived(hidden ? undefined : sessions.list.find((x) => x.id === id));

	// A work or group session's goal, for the link to its page. A group session carries its own.
	let setupGoal = $state('');
	const goalId = $derived(s?.goalId || setupGoal);
	$effect(() => {
		setupGoal = '';
		if (s?.purpose !== 'work') return;
		const session = s.id;
		void goal.listGoals({}).then((r) => (setupGoal = r.goals.find((g) => g.sessionId === session)?.id ?? ''));
	});

	let error = $state('');
	async function act(call: () => Promise<unknown>) {
		error = '';
		try {
			await call();
		} catch (e) {
			error = ConnectError.from(e).rawMessage;
		}
	}
	const live = $derived(!!s && isLive(s));
</script>

<Title page={s ? sessionName(s) : 'Terminal'} />

{#if hidden}
	{#if mode.known}<EmptyState title={mode.current === Mode.PAIR ? 'This session is hidden in Pair mode.' : 'This session is hidden in Quiet mode.'} text="It is kept, and shows again in Assistant mode." />{/if}
{:else}

<div class="grid h-full min-h-0 grid-cols-[minmax(0,1fr)] grid-rows-[auto_minmax(0,1fr)]">
	<Toolbar title={s ? sessionName(s) : 'Terminal'} sub={s?.cwd}>
		{#if s?.stallSinceMs}<span data-testid="terminal-stall" role="status" class="text-[length:var(--type-control)] text-[var(--ds-warning)]">{stallLabel(s.purpose === 'review', s.stallSinceMs)}</span>{/if}
		{#if goalId}<a class="text-[length:var(--type-control)] underline" href="{resolve('/local/goal')}?id={encodeURIComponent(goalId)}">Open the goal</a>{/if}
		{#if s?.title}<span class="text-[length:var(--type-caption)] text-muted-foreground">{sessionPlace(s)}</span>{/if}
		{#if s?.folderGone}<span class="text-[length:var(--type-caption)] text-[var(--ds-warning)]">folder gone</span>{/if}
		{#if s && !s.folderGone}
			<a class={btn('ghost')} href="{resolve('/local/review')}?path={encodeURIComponent(s.cwd)}" onclick={() => showInDock(s.id)} aria-label="Back to the review, the session in the dock">Collapse</a>
		{/if}
		{#if s?.state}
			{#if s.state === 'crashing' || s.state === 'awaiting' || s.state === 'waiting'}<span class="text-[length:var(--type-control)] {s.state === 'crashing' ? 'text-[var(--ds-warning)]' : 'text-muted-foreground'}" role="status">{stateLabel(s)}</span>{/if}
			{#if s.purpose === 'review' || s.purpose === 'council'}
				{#if live}<button type="button" class={btn()} onclick={() => act(() => terminal.cancelSession({ id }))}>Stop</button>{/if}
			{:else}
				<StartGoal {s} {act} />
				{#if s.state === 'running'}<button type="button" class={btn()} onclick={() => act(() => terminal.pauseSession({ id }))}>Pause</button>
					<button type="button" class={btn()} title="Ends the CLI and reopens the same conversation. A group it builds stays as it is." onclick={() => act(() => terminal.restartSession({ id }))}>Restart</button>{/if}
				{#if s.state === 'paused' || s.state === 'awaiting' || s.resumable}<button type="button" class={btn()} onclick={() => act(() => terminal.resumeSession({ id }))}>Resume</button>{/if}
				{#if s.purpose === 'repo'}<Checkbox class="gap-1.5 text-[13px]" title="Anvil types one line into the session when its group's CI, AI review or PR changes" checked={s.notify} onchange={(on: boolean) => act(() => terminal.setSessionNotify({ id, on }))}>PR updates</Checkbox>{/if}
				{#if live}<CancelSession {s} {act} />{/if}
			{/if}
			{#if s.canClose}<button type="button" class={btn('primary')} onclick={() => act(() => terminal.closeSession({ id }))}>Close</button>{/if}
		{:else}
			{#if s?.running}<button type="button" class={btn()} onclick={() => act(() => terminal.stopTerminal({ id }))}>Stop</button>{/if}
			{#if s?.resumable}<button type="button" class={btn()} onclick={() => act(() => terminal.resumeTerminal({ id }))}>Resume</button>{/if}
		{/if}
	</Toolbar>
	<div class="flex min-h-0 min-w-0 flex-col gap-2">
		{#if error}<p role="alert" class="text-[var(--ds-danger)]">{error}</p>{/if}
		{#if !s || s.running}
			<!-- Flush: the terminal runs to the panel's border, which is the panel's resize edge. -->
			<div class="flex min-h-0 flex-1 bg-black">
				{#key id}<Terminal {id} flush />{/key}
				<SessionPanels {id} {s} />
			</div>
		{:else if s.state === 'waiting'}
			<p class="text-[length:var(--type-control)] text-muted-foreground" role="status">It starts at its turn.</p>
		{:else}
			<p class="text-[length:var(--type-control)] text-muted-foreground" role="status">{s.state === 'closed' ? 'Closed' : s.state === 'cancelled' ? 'Cancelled' : s.state === 'paused' ? 'Paused' : s.state === 'awaiting' ? 'At rest since' : 'Ended'} {new Date(s.endedAt).toLocaleString()}{s.exitCode ? ` (exit ${s.exitCode})` : ''}. Its last screen:</p>
			<pre class="min-h-0 flex-1 overflow-auto rounded-md bg-black p-2 font-code text-[13px] text-white" data-testid="last-screen">{s.lastScreen}</pre>
		{/if}
	</div>
</div>
{/if}
