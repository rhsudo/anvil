<!--
	A worktree's terminal sessions beside its review (agent terminals): one tab per session in this folder, a New
	session form, and Expand to see the chosen one at full width.
-->
<script lang="ts">
	import { resolve } from '$app/paths';
	import NewTerminal from './NewTerminal.svelte';
	import SidePanel from './SidePanel.svelte';
	import Terminal from './Terminal.svelte';
	import { kindLabel, sessions } from './terminals.svelte.ts';
	import { btn } from '@anvil/design-system';

	let { cwd, selected = $bindable(''), onclose }: { cwd: string; selected?: string; onclose: () => void } = $props();

	// A repository session shows on its group's worktree too.
	const here = $derived(sessions.list.filter((s) => (s.cwd === cwd || s.worktree === cwd) && s.running));
	let adding = $state(false);
	/** A tab's name: the session's title, else its CLI. */
	const label = (s: (typeof here)[number]) => s.title || kindLabel(s.kind);
	/** " 2" for the second session of the same name started here (the list is newest first); nothing when it is alone. */
	function numbered(s: (typeof here)[number]) {
		const same = here.filter((x) => label(x) === label(s));
		return same.length > 1 ? ` ${same.length - same.indexOf(s)}` : '';
	}
	// The chosen session, else the newest running one here.
	const shown = $derived(adding ? '' : here.some((s) => s.id === selected) ? selected : (here[0]?.id ?? ''));
</script>

<SidePanel title="Terminal" {onclose}>
	{#snippet header()}
		<div class="flex flex-wrap items-center gap-1" role="tablist" aria-label="Sessions">
			{#each here as s (s.id)}
				<button
					type="button"
					role="tab"
					aria-selected={s.id === shown}
					class="{btn('ghost')} {s.id === shown ? 'bg-accent text-foreground' : ''}"
					onclick={() => ((selected = s.id), (adding = false))}
					title={s.title ? kindLabel(s.kind) : undefined}
					><span class="inline-block max-w-[16rem] truncate align-bottom">{label(s)}{numbered(s)}</span>{#if s.attention}<span class="ml-1 inline-block size-2 rounded-full bg-[var(--ds-warning)]" aria-label="wants you"></span>{/if}</button
				>
			{/each}
			<button type="button" class={btn('ghost')} aria-pressed={adding || !shown} onclick={() => (adding = true)}>+ New session</button>
			{#if shown}<a class="{btn('ghost')} ml-auto" href="{resolve('/local/terminal')}?id={encodeURIComponent(shown)}">Expand</a>{/if}
		</div>
	{/snippet}
	{#if shown}
		{#key shown}<Terminal id={shown} />{/key}
	{:else}
		<NewTerminal
			{cwd}
			onstarted={(id: string) => {
				selected = id;
				adding = false;
			}}
			oncancel={here.length ? () => (adding = false) : undefined}
		/>
	{/if}
</SidePanel>
