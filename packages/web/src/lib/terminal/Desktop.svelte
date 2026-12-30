<!--
	A session's page on a computer, at full width: opened from the session list or expanded from a review's
	panel. Back to the review returns to that panel with the same session. An ended one shows its last screen, and an
	agent's conversation can be resumed from here. A New issue session has Pause/Resume, Restart, Cancel and Close (once
	its issue is approved; Close saves it) instead of Stop, and restarts by itself when its CLI exits. A goal setup session
	shows its interview, facts or plan beside the terminal; Close (once the plan is approved) stores the goal. A group
	session shows its group's steps beside the terminal, live, and what its finish_group runs (the touched tests, the
	review) with Stop; a passing finish_group closes the group itself, and Close is there when that close refused.
	Its behaviour is session.svelte.ts's.
-->
<script lang="ts">
	import { resolve } from '$app/paths';
	import { btn, Checkbox, EmptyState, press, Toolbar } from '@anvil/design-system';
	import CancelSession from '#lib/CancelSession.svelte';
	import { stateLabel } from '#lib/consoleLayout.ts';
	import { mode } from '#lib/mode.svelte.ts';
	import SessionPanels from '#lib/SessionPanels.svelte';
	import { stallLabel } from '#lib/stall.ts';
	import StartGoal from '#lib/StartGoal.svelte';
	import Terminal from '#lib/Terminal.svelte';
	import { sessionName, sessionPlace, showInDock } from '#lib/terminals.svelte.ts';
	import { Mode } from '../../client/anvil/v1/settings_pb.ts';
	import { restText } from './actions.ts';
	import type { SessionPage } from './session.svelte.ts';

	let { session }: { session: SessionPage } = $props();

	const { id, s, hidden, goalId, does, act } = $derived(session);
</script>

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
		{/if}
		{#if s}
			{#if does.stop}<button type="button" class={btn()} onclick={press(() => act(does.stop!))}>Stop</button>{/if}
			<StartGoal {s} {act} />
			{#if does.pause}<button type="button" class={btn()} onclick={press(() => act(does.pause!))}>Pause</button>{/if}
			{#if does.restart}<button type="button" class={btn()} title="Ends the CLI and reopens the same conversation. A group it builds stays as it is." onclick={press(() => act(does.restart!))}>Restart</button>{/if}
			{#if does.resume}<button type="button" class={btn()} onclick={press(() => act(does.resume!))}>Resume</button>{/if}
			{#if does.updates}<Checkbox class="gap-1.5 text-[13px]" title="Anvil types one line into the session when its group's CI, AI review or PR changes" checked={s.notify} onchange={(on: boolean) => act(() => does.updates!(on))}>PR updates</Checkbox>{/if}
			{#if does.cancel}<CancelSession {s} {act} />{/if}
			{#if does.close}<button type="button" class={btn('primary')} onclick={press(() => act(does.close!))}>Close</button>{/if}
		{/if}
	</Toolbar>
	<div class="flex min-h-0 min-w-0 flex-col gap-2">
		{#if session.error}<p role="alert" class="text-[var(--ds-danger)]">{session.error}</p>{/if}
		{#if !s || s.running}
			<!-- Flush: the terminal runs to the panel's border, which is the panel's resize edge. -->
			<div class="flex min-h-0 flex-1 bg-black">
				{#key id}<Terminal {id} flush />{/key}
				<SessionPanels {id} {s} />
			</div>
		{:else}
			<p class="text-[length:var(--type-control)] text-muted-foreground" role="status">{restText(s)}</p>
			{#if s.state !== 'waiting'}<pre class="min-h-0 flex-1 overflow-auto rounded-md bg-black p-2 font-code text-[13px] text-white" data-testid="last-screen">{s.lastScreen}</pre>{/if}
		{/if}
	</div>
</div>
{/if}
