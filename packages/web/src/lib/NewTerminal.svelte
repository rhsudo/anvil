<!--
	Starts a terminal session in a folder (agent terminals): Claude Code or pi, with an optional first prompt, or a
	plain shell. The CLI runs as you, with your own setup plus Anvil's MCP server, and stays interactive after the
	prompt. Or it reopens a conversation of yours by its id, history and all.
-->
<script lang="ts">
	import Editor from './Editor.svelte';
	import { ConnectError } from '@connectrpc/connect';
	import { terminal } from './api.ts';
	import { btn, seg, segItem, TextField } from '@anvil/design-system';
	import { assistant } from './mode.svelte.ts';
	import PiModel from './PiModel.svelte';

	let { cwd, onstarted, oncancel }: { cwd: string; onstarted: (id: string) => void; oncancel?: () => void } = $props();

	let picked = $state('claude');
	// Quiet mode offers a shell only; the reader's pick comes back with Assistant mode.
	const kind = $derived(assistant() ? picked : 'shell');
	let prompt = $state('');
	let model = $state('');
	let resume = $state('');
	let busy = $state(false);
	/** The reader asked to resume a conversation by its id (Resume by id…). */
	let asking = $state(false);
	/** pi starts a conversation; one reopened by its id is sent no model. */
	const picksModel = $derived(kind === 'pi' && !resume.trim());
	const choice = `${segItem} relative inline-flex cursor-pointer items-center has-checked:bg-card has-checked:font-medium has-checked:text-foreground has-checked:shadow-[0_0_0_1px_var(--border)] has-focus-visible:ring-2 has-focus-visible:ring-ring`;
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
				resume: agent ? resume.trim() : '',
				model: picksModel ? model : ''
			});
			prompt = '';
			resume = '';
			asking = false;
			onstarted(r.session?.id ?? '');
		} catch (err) {
			error = ConnectError.from(err).rawMessage;
		} finally {
			busy = false;
		}
	}
</script>

<form class="flex flex-col gap-3" onsubmit={start} aria-label="New session">
	<!-- The CLI: a segmented switch over radios (the keyboard and labels work as a radio group's). -->
	<fieldset class="{seg} self-start">
		<legend class="sr-only">Run</legend>
		{#each assistant() ? [['claude', 'Claude Code'], ['pi', 'pi'], ['shell', 'Shell']] : [['shell', 'Shell']] as [value, text] (value)}
			<label class={choice}><input class="absolute inset-0 cursor-pointer opacity-0" type="radio" name="kind" {value} checked={kind === value} onchange={() => (picked = value)} />{text}</label>
		{/each}
	</fieldset>
	{#if picksModel}<PiModel bind:value={model} disabled={busy} />{/if}
	{#if kind !== 'shell'}
		{#if asking || resume.trim()}
			<TextField bind:value={resume} label="Resume a conversation (optional)" placeholder="Its id, from your {kind === 'claude' ? 'Claude Code' : 'pi'} setup" />
		{/if}
		{#if !resume.trim()}
			<Editor bind:value={prompt} label="First prompt" placeholder="First prompt (optional): what should it do? You can keep talking to it afterwards." height={72} autofocus={false} />
		{/if}
	{/if}
	{#if error}<p role="alert" class="text-[var(--ds-danger)]">{error}</p>{/if}
	<div class="flex items-center gap-2">
		<span
			class="mr-auto min-w-0 truncate text-[length:var(--type-caption)] text-muted-foreground"
			title="Runs in {cwd} as you, with your own skills, plugins and MCP servers{kind === 'shell' ? '.' : ", plus Anvil's tools (issues, CI). Model calls it makes are not in Anvil's model queue."}"
			>Runs in {cwd.split('/').filter(Boolean).pop()} as you</span
		>
		{#if kind !== 'shell' && !asking && !resume.trim()}
			<button type="button" class="text-[length:var(--type-caption)] text-muted-foreground underline hover:text-foreground" onclick={() => (asking = true)}>Resume by id…</button>
		{/if}
		{#if oncancel}<button type="button" class={btn('ghost')} onclick={oncancel}>Cancel</button>{/if}
		<button class={btn('primary')} disabled={busy}>Start</button>
	</div>
</form>
