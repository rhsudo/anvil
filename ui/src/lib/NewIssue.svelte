<!--
	New issue (goals/new-issue): you write the problem, then start Claude Code or pi on it. The agent interviews you
	in its terminal, using Anvil's own CLI directory with the new-issue skill and Anvil's MCP tools, and proposes the
	issue for your decision.
-->
<script lang="ts">
	import { ConnectError } from '@connectrpc/connect';
	import { terminal } from './api.ts';
	import Editor from './Editor.svelte';
	import { btn } from '@anvil/design-system';

	let { cwd, onstarted, oncancel }: { cwd: string; onstarted: (id: string) => void; oncancel?: () => void } = $props();

	let problem = $state('');
	let busy = $state(false);
	let error = $state('');

	async function start(kind: 'claude' | 'pi') {
		busy = true;
		error = '';
		try {
			const r = await terminal.startTerminal({ kind, cwd, prompt: problem, purpose: 'issue' });
			onstarted(r.session?.id ?? '');
		} catch (err) {
			error = ConnectError.from(err).rawMessage;
		} finally {
			busy = false;
		}
	}
</script>

<div class="flex flex-col gap-2" role="form" aria-label="New issue">
	<Editor bind:value={problem} label="The problem" placeholder="What's wrong or missing, in your words. The agent asks the rest, one question at a time." />
	<p class="text-[length:var(--type-caption)] text-muted-foreground">
		Runs in {cwd} with Anvil's own setup for the CLI (its issue skill and MCP tools). Nothing is saved or filed until you decide.
	</p>
	{#if error}<p role="alert" class="text-[var(--ds-danger)]">{error}</p>{/if}
	<div class="flex gap-2">
		<button type="button" class={btn('primary')} disabled={busy || !problem.trim()} onclick={() => start('claude')}>Start with Claude Code</button>
		<button type="button" class={btn()} disabled={busy || !problem.trim()} onclick={() => start('pi')}>Start with pi</button>
		{#if oncancel}<button type="button" class={btn('ghost')} onclick={oncancel}>Cancel</button>{/if}
	</div>
</div>
