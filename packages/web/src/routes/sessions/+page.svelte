<!-- The phone's Sessions tab: every session with its state, those that want you first. Each opens its own page. -->
<script lang="ts">
	import { resolve } from '$app/paths';
	import { PhoneRow, phone, type Tone } from '@anvil/design-system';
	import Title from '#lib/Title.svelte';
	import { stateLabel } from '#lib/consoleLayout.ts';
	import { waiting } from '#lib/issues.svelte.ts';
	import { assistant } from '#lib/mode.svelte.ts';
	import { sessionName, sessionPlace, sessions } from '#lib/terminals.svelte.ts';
	import type { TerminalSession } from '../../client/anvil/v1/terminal_pb.ts';

	const wants = (s: TerminalSession) => s.attention || waiting(s.id);
	// Pair and Quiet modes: shells only, as in the desktop's console.
	const list = $derived(sessions.list.filter((s) => assistant() || s.kind === 'shell').sort((a, b) => Number(wants(b)) - Number(wants(a))));

	function stateOf(s: TerminalSession): { word: string; tone: Tone } {
		if (wants(s)) return { word: 'wants you', tone: 'warn' };
		if (s.state && s.state !== 'running') return { word: stateLabel(s), tone: s.state === 'crashing' ? 'warn' : 'muted' };
		return s.running ? { word: 'running', tone: 'ok' } : { word: 'ended', tone: 'muted' };
	}
</script>

<Title page="Sessions" />
<div class="h-full overflow-y-auto">
	{#if sessions.problem}<p role="alert" class="{phone.heading} px-4 py-3">{sessions.problem}</p>{/if}
	{#each list as s (s.id)}
		{@const state = stateOf(s)}
		<PhoneRow title={sessionName(s)} sub={[state.word, s.title && sessionPlace(s)].filter(Boolean).join(' · ')} dot={state.tone} href="{resolve('/local/terminal')}?id={encodeURIComponent(s.id)}" />
	{:else}
		{#if sessions.loaded}<p class="{phone.heading} px-4 py-8 text-center">No sessions yet.</p>{/if}
	{/each}
</div>
