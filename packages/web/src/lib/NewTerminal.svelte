<!--
	Starts a terminal session in a folder (agent terminals): Claude Code or pi, with an optional first prompt, or a
	plain shell. The CLI runs as you, with your own setup plus Anvil's MCP server, and stays interactive after the
	prompt. Or it reopens a conversation of yours by its id, history and all.
-->
<script lang="ts">
	import Editor from './Editor.svelte';
	import { btn, seg, segItem, TextField } from '@anvil/design-system';
	import PiModel from './PiModel.svelte';
	import { NewSession } from './terminal/newSession.svelte.ts';

	let { cwd, onstarted, oncancel }: { cwd: string; onstarted: (id: string) => void; oncancel?: () => void } = $props();

	const form = new NewSession(
		() => cwd,
		(id) => onstarted(id)
	);
	const choice = `${segItem} relative inline-flex cursor-pointer items-center has-checked:bg-card has-checked:font-medium has-checked:text-foreground has-checked:shadow-[0_0_0_1px_var(--border)] has-focus-visible:ring-2 has-focus-visible:ring-ring`;
</script>

<form
	class="flex flex-col gap-3"
	onsubmit={(e) => {
		e.preventDefault();
		void form.start();
	}}
	aria-label="New session"
>
	<!-- The CLI: a segmented switch over radios (the keyboard and labels work as a radio group's). -->
	<fieldset class="{seg} self-start">
		<legend class="sr-only">Run</legend>
		{#each form.kinds as k (k.kind)}
			<label class={choice}><input class="absolute inset-0 cursor-pointer opacity-0" type="radio" name="kind" value={k.kind} checked={form.kind === k.kind} onchange={() => form.pick(k.kind)} />{k.label}</label>
		{/each}
	</fieldset>
	{#if form.picksModel}<PiModel bind:value={form.starter.piModel} disabled={form.busy} />{/if}
	{#if form.kind !== 'shell'}
		{#if form.asking || form.resume.trim()}
			<TextField bind:value={form.resume} label="Resume a conversation (optional)" placeholder="Its id, from your {form.kind === 'claude' ? 'Claude Code' : 'pi'} setup" />
		{/if}
		{#if !form.resume.trim()}
			<Editor bind:value={form.prompt} label="First prompt" placeholder="First prompt (optional): what should it do? You can keep talking to it afterwards." height={72} autofocus={false} />
		{/if}
	{/if}
	{#if form.error}<p role="alert" class="text-[var(--ds-danger)]">{form.error}</p>{/if}
	<div class="flex items-center gap-2">
		<span
			class="mr-auto min-w-0 truncate text-[length:var(--type-caption)] text-muted-foreground"
			title="Runs in {cwd} as you, with your own skills, plugins and MCP servers{form.kind === 'shell' ? '.' : ", plus Anvil's tools (issues, CI). Model calls it makes are not in Anvil's model queue."}"
			>Runs in {cwd.split('/').filter(Boolean).pop()} as you</span
		>
		{#if form.kind !== 'shell' && !form.asking && !form.resume.trim()}
			<button type="button" class="text-[length:var(--type-caption)] text-muted-foreground underline hover:text-foreground" onclick={() => (form.asking = true)}>Resume by id…</button>
		{/if}
		{#if oncancel}<button type="button" class={btn('ghost')} onclick={oncancel}>Cancel</button>{/if}
		<button class={btn('primary')} disabled={form.busy}>Start</button>
	</div>
</form>
