<!--
	Starts a terminal session in a folder (agent terminals): Claude Code or pi, with an optional first prompt, or a
	plain shell. The CLI runs as you, with your own setup plus Anvil's MCP server, and stays interactive after the
	prompt. Or it reopens a conversation of yours by its id, history and all.
-->
<script lang="ts">
	import Editor from './Editor.svelte';
	import { ConnectError } from '@connectrpc/connect';
	import { terminal } from './api.ts';
	import { btn, fieldLabel, TextField } from '@anvil/design-system';

	let { cwd, onstarted, oncancel }: { cwd: string; onstarted: (id: string) => void; oncancel?: () => void } = $props();

	let kind = $state('claude');
	let prompt = $state('');
	let resume = $state('');
	let busy = $state(false);
	let error = $state('');

	async function start(e: SubmitEvent) {
		e.preventDefault();
		busy = true;
		error = '';
		try {
			const agent = kind !== 'shell';
			const r = await terminal.startTerminal({
				kind,
				cwd,
				prompt: agent && !resume.trim() ? prompt : '',
				resume: agent ? resume.trim() : ''
			});
			prompt = '';
			resume = '';
			onstarted(r.session?.id ?? '');
		} catch (err) {
			error = ConnectError.from(err).rawMessage;
		} finally {
			busy = false;
		}
	}
</script>

<form class="flex flex-col gap-2" onsubmit={start} aria-label="New session">
	<fieldset class="flex items-center gap-3 text-[length:var(--type-control)]">
		<legend class="sr-only">Run</legend>
		{#each [['claude', 'Claude Code'], ['pi', 'pi'], ['shell', 'Shell']] as [value, text] (value)}
			<label class="flex items-center gap-1"><input type="radio" name="kind" {value} bind:group={kind} />{text}</label>
		{/each}
	</fieldset>
	{#if kind !== 'shell'}
		<TextField bind:value={resume} label="Resume a conversation (optional)" placeholder="Its id, from your {kind === 'claude' ? 'Claude Code' : 'pi'} setup" />
		{#if !resume.trim()}
			<div class="flex flex-col gap-1">
				<span class={fieldLabel}>First prompt (optional)</span>
				<Editor bind:value={prompt} label="First prompt" placeholder="What should it do? You can keep talking to it afterwards." height={90} autofocus={false} />
			</div>
		{/if}
	{/if}
	<p class="text-[length:var(--type-caption)] text-muted-foreground">
		Runs in {cwd} as you, with your own skills, plugins and MCP servers{kind === 'shell' ? '' : ", plus Anvil's tools (issues, CI)"}. Model calls it makes are not in Anvil's model queue.
	</p>
	{#if error}<p role="alert" class="text-[var(--ds-danger)]">{error}</p>{/if}
	<div class="flex gap-2">
		<button class={btn('primary')} disabled={busy}>Start</button>
		{#if oncancel}<button type="button" class={btn('ghost')} onclick={oncancel}>Cancel</button>{/if}
	</div>
</form>
