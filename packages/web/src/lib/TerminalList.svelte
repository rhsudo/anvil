<!--
	Every terminal session (agent terminals): what runs where, with Open, Stop and Stop all; ended ones stay until
	dismissed, and an agent's conversation can be resumed. A dot marks a session that wants you (it rang the bell, or an
	agent went quiet after your input). Sessions run in the `anvil pty` helper and outlive an Anvil restart. A New issue
	session shows its state and has Pause, Cancel and Close on its page instead of Stop.
-->
<script lang="ts">
	import { resolve } from '$app/paths';
	import { ConnectError } from '@connectrpc/connect';
	import { terminal } from './api.ts';
	import { dismissable, sessionName, sessionPlace, sessions, showInDock } from './terminals.svelte.ts';
	import { waiting } from './issues.svelte.ts';
	import { btn, PaneTitle } from '@anvil/design-system';

	import type { TerminalSession } from '../client/anvil/v1/terminal_pb.ts';

	/** The sessions to list: what the console shows (Quiet mode: shells only). */
	let { list }: { list: TerminalSession[] } = $props();
	let error = $state('');
	const running = $derived(list.filter((s) => s.running).length);

	async function act(call: () => Promise<unknown>) {
		error = '';
		try {
			await call();
		} catch (e) {
			error = ConnectError.from(e).rawMessage;
		}
	}
	const when = (iso: string) => (iso ? new Date(iso).toLocaleString() : '');
</script>

<!-- A pane in the dock, in place of a terminal: its title row, then the sessions scroll. -->
<section class="grid min-h-0 grid-rows-[auto_auto_minmax(0,1fr)]" aria-label="Terminal sessions">
	<PaneTitle title="Terminal sessions" count={list.length}>
		{#if running > 1}<button type="button" class={btn('ghost')} onclick={() => act(() => terminal.stopAllTerminals({}))}>Stop all</button>{/if}
	</PaneTitle>
	<div>
		{#if error}<p role="alert" class="m-0 px-3 py-2 font-sans text-[12px] text-[var(--ds-danger)]">{error}</p>{/if}
		{#if sessions.problem}
			<div role="alert" class="flex items-center gap-2 border-b border-[var(--ds-line)] px-3 py-2 font-sans text-[12px] text-[var(--ds-warning)]">
				<span class="mr-auto">{sessions.problem}</span>
				<button type="button" class={btn()} onclick={() => act(() => terminal.restartTerminalHelper({}))}>Restart helper</button>
			</div>
		{/if}
	</div>
	<div class="min-h-0 overflow-y-auto">
		{#if !list.length}
			<p class="m-0 px-3 py-3 font-sans text-[12px] text-muted-foreground">None. Start one with New session on a repository or worktree.</p>
		{/if}
		<ul class="m-0 list-none p-0">
			{#each list as s (s.id)}
				<li class="grid gap-0.5 border-b border-[var(--ds-line)] px-3 py-1.5" data-testid="terminal-session">
					<div class="flex min-w-0 items-center gap-2">
						{#if s.attention}<span class="size-[7px] flex-none rounded-full bg-[var(--ds-warning)]" title="Wants you" aria-label="Wants you"></span>{/if}
						{#if s.running}
							<button type="button" class="min-w-0 flex-1 truncate text-left font-mono text-[12px] text-foreground hover:underline" onclick={() => showInDock(s.id)}>{sessionName(s)}</button>
						{:else}
							<a class="min-w-0 flex-1 truncate font-mono text-[12px] text-foreground hover:underline" href="{resolve('/local/terminal')}?id={encodeURIComponent(s.id)}"
								>{sessionName(s)}</a
							>
						{/if}
						{#if s.running}
							{#if !s.state}<button type="button" class="rounded-[var(--ds-radius)] px-1.5 font-sans text-[12px] text-muted-foreground hover:bg-muted hover:text-foreground" onclick={() => act(() => terminal.stopTerminal({ id: s.id }))}>Stop</button>{/if}
						{:else}
							{#if s.resumable}<button type="button" class="rounded-[var(--ds-radius)] px-1.5 font-sans text-[12px] text-muted-foreground hover:bg-muted hover:text-foreground" onclick={() => act(() => terminal.resumeTerminal({ id: s.id }))}>Resume</button>{/if}
							{#if dismissable(s)}<button type="button" class="rounded-[var(--ds-radius)] px-1.5 font-sans text-[12px] text-muted-foreground hover:bg-muted hover:text-foreground" onclick={() => act(() => terminal.dismissTerminal({ id: s.id }))}>Dismiss</button>{/if}
						{/if}
					</div>
					{#if waiting(s.id)}<span class="font-sans text-[12px] font-medium text-[var(--ds-warning)]">waiting for you</span>{/if}
					{#if s.prompt && !s.title}<span class="truncate font-sans text-[12px] text-muted-foreground" title={s.prompt}>{s.prompt}</span>{/if}
					<span class="font-sans text-[12px] text-muted-foreground">
						{#if s.title}<span title={s.prompt || undefined}>{sessionPlace(s)} · </span>{/if}
						{#if s.folderGone}<span class="text-[var(--ds-warning)]">folder gone · </span>{/if}
						{#if s.state === 'crashing'}<span class="text-[var(--ds-warning)]">keeps exiting · </span>
						{:else if s.state && s.state !== 'running'}{s.state} · {/if}
						{s.running ? `running since ${when(s.startedAt)}` : `ended ${when(s.endedAt)}${s.exitCode ? ` (exit ${s.exitCode})` : ''}`}
					</span>
				</li>
			{/each}
		</ul>
	</div>
</section>
