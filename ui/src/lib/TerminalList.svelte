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
	import { folderName, kindLabel, sessions } from './terminals.svelte.ts';
	import { waiting } from './issues.svelte.ts';
	import { ghost, secondary } from './ui.ts';

	let error = $state('');
	const running = $derived(sessions.list.filter((s) => s.running).length);

	async function act(call: () => Promise<unknown>) {
		error = '';
		try {
			await call();
		} catch (e) {
			error = ConnectError.from(e).rawMessage;
		}
	}
	const when = (iso: string) => (iso ? new Date(iso).toLocaleString() : '');
	const settled = (state: string) => !state || state === 'closed' || state === 'cancelled';
</script>

<section id="terminals" class="flex flex-col gap-2" aria-labelledby="terminals-title">
	<div class="flex items-center gap-3">
		<h2 id="terminals-title" class="mr-auto font-semibold">Terminal sessions</h2>
		{#if running > 1}<button type="button" class={secondary} onclick={() => act(() => terminal.stopAllTerminals({}))}>Stop all</button>{/if}
	</div>
	{#if error}<p role="alert" class="text-destructive">{error}</p>{/if}
	{#if sessions.problem}
		<div role="alert" class="flex items-center gap-3 rounded-md border border-amber-500/50 p-2 text-[length:var(--type-control)]">
			<span class="mr-auto">{sessions.problem}</span>
			<button type="button" class={secondary} onclick={() => act(() => terminal.restartTerminalHelper({}))}>Restart helper</button>
		</div>
	{/if}
	{#if !sessions.list.length}
		<p class="text-[length:var(--type-control)] text-muted-foreground">None. Start one with New session on a repository or worktree below.</p>
	{/if}
	<ul class="flex flex-col">
		{#each sessions.list as s (s.id)}
			<li class="flex items-baseline gap-3 rounded-md px-2 py-1.5 hover:bg-accent" data-testid="terminal-session">
				{#if s.attention}<span class="size-2 self-center rounded-full bg-amber-500" title="Wants you" aria-label="Wants you"></span>{/if}
				<a class="font-medium hover:underline" href="{resolve('/local/terminal')}?id={encodeURIComponent(s.id)}">{kindLabel(s.kind)} · {folderName(s.cwd)}</a>
				{#if waiting(s.id)}<span class="text-[length:var(--type-caption)] font-medium text-amber-600 dark:text-amber-400">waiting for you</span>{/if}
				{#if s.prompt}<span class="max-w-64 truncate text-[length:var(--type-caption)] text-muted-foreground" title={s.prompt}>{s.prompt}</span>{/if}
				<span class="ml-auto text-[length:var(--type-caption)] text-muted-foreground">
					{#if s.folderGone}<span class="text-amber-600 dark:text-amber-400">folder gone · </span>{/if}
					{#if s.state === 'crashing'}<span class="text-amber-600 dark:text-amber-400">keeps exiting · </span>
					{:else if s.state && s.state !== 'running'}{s.state} · {/if}
					{s.running ? `running since ${when(s.startedAt)}` : `ended ${when(s.endedAt)}${s.exitCode ? ` (exit ${s.exitCode})` : ''}`}
				</span>
				{#if s.running}
					{#if !s.state}<button type="button" class={ghost} onclick={() => act(() => terminal.stopTerminal({ id: s.id }))}>Stop</button>{/if}
				{:else}
					{#if s.resumable}<button type="button" class={ghost} onclick={() => act(() => terminal.resumeTerminal({ id: s.id }))}>Resume</button>{/if}
					{#if settled(s.state)}<button type="button" class={ghost} onclick={() => act(() => terminal.dismissTerminal({ id: s.id }))}>Dismiss</button>{/if}
				{/if}
			</li>
		{/each}
	</ul>
</section>
