<!--
	One terminal session at full width (agent terminals): opened from the session list or expanded from a review's
	panel. Back to the review returns to that panel with the same session.
-->
<script lang="ts">
	import { page } from '$app/state';
	import { resolve } from '$app/paths';
	import { terminal } from '#lib/api.ts';
	import Terminal from '#lib/Terminal.svelte';
	import { folderName, kindLabel, sessions } from '#lib/terminals.svelte.ts';
	import { ghost, secondary } from '#lib/ui.ts';

	const id = $derived(page.url.searchParams.get('id') ?? '');
	const s = $derived(sessions.list.find((x) => x.id === id));
</script>

<svelte:head><title>{s ? `${kindLabel(s.kind)} · ${folderName(s.cwd)}` : 'Terminal'} · Anvil</title></svelte:head>

<div class="flex min-h-0 flex-1 flex-col gap-2 pb-4">
	<header class="flex shrink-0 items-center gap-3">
		<h1 class="mr-auto text-xl font-semibold tracking-tight">{s ? `${kindLabel(s.kind)} · ${folderName(s.cwd)}` : 'Terminal'}</h1>
		{#if s?.folderGone}<span class="text-[length:var(--type-caption)] text-amber-600 dark:text-amber-400">folder gone</span>{/if}
		{#if s && !s.folderGone}
			<a class={ghost} href="{resolve('/local/review')}?path={encodeURIComponent(s.cwd)}&terminal={encodeURIComponent(s.id)}" aria-label="Back to the review panel">Collapse</a>
		{/if}
		{#if s?.running}<button type="button" class={secondary} onclick={() => void terminal.stopTerminal({ id })}>Stop</button>{/if}
	</header>
	{#if s}<p class="text-[length:var(--type-control)] text-muted-foreground">{s.cwd}</p>{/if}
	{#key id}<Terminal {id} />{/key}
</div>
