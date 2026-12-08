<!--
	Starts a terminal session in a folder (agent terminals): Claude Code or pi, with an optional first prompt, or a
	plain shell. The CLI runs as you, with your own setup plus Anvil's MCP server, and stays interactive after the
	prompt. Or it reopens a conversation of yours by its id, history and all. Or, ticked, it's the repository's session,
	which drives its goals and groups itself.
-->
<script lang="ts">
	import { ConnectError } from '@connectrpc/connect';
	import { terminal } from './api.ts';
	import { btn, fieldLabel, textarea, TextField } from '@anvil/design-system';

	// `offerRepo`: only where the started session is shown by id (Local). A repository session runs in the main checkout,
	// so a worktree's panel, which lists the sessions in its own folder, would never show it.
	let {
		cwd,
		onstarted,
		oncancel,
		offerRepo = false
	}: { cwd: string; onstarted: (id: string) => void; oncancel?: () => void; offerRepo?: boolean } = $props();

	let kind = $state('claude');
	let prompt = $state('');
	let resume = $state('');
	/** The repository's session: one per repository, with Anvil's goal and group tools (docs/decisions.md). */
	let repo = $state(false);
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
				resume: agent ? resume.trim() : '',
				purpose: agent && offerRepo && repo ? 'repo' : ''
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
		{#if offerRepo}
			<label class="flex items-center gap-1 text-[length:var(--type-control)]">
				<input type="checkbox" bind:checked={repo} />Repository session: drives this repository's goals and groups itself
			</label>
		{/if}
		<TextField bind:value={resume} label="Resume a conversation (optional)" placeholder="Its id, from your {kind === 'claude' ? 'Claude Code' : 'pi'} setup" />
		{#if !resume.trim()}
			<label class="flex flex-col gap-1">
				<span class={fieldLabel}>First prompt (optional)</span>
				<textarea rows="3" class={textarea} bind:value={prompt} placeholder="What should it do? You can keep talking to it afterwards."></textarea>
			</label>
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
