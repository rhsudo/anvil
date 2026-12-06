<script lang="ts">
	import '../app.css';
	import { onMount } from 'svelte';
	import { page } from '$app/state';
	import { resolve } from '$app/paths';
	import favicon from '#lib/assets/favicon.svg';
	import ModelQueue from '#lib/ModelQueue.svelte';
	import TerminalCount from '#lib/TerminalCount.svelte';
	import { watchTerminals } from '#lib/terminals.svelte.ts';
	import { pollHealth, server } from '#lib/health.svelte.ts';
	import { openExternal } from '#lib/ipc.ts';
	import type { LayoutProps } from './$types';

	let { children }: LayoutProps = $props();

	// The tokens' dark palette follows the system setting.
	onMount(() => {
		const dark = matchMedia('(prefers-color-scheme: dark)');
		const apply = () => document.documentElement.classList.toggle('dark', dark.matches);
		apply();
		dark.addEventListener('change', apply);
		return () => dark.removeEventListener('change', apply);
	});

	// Terminal sessions (the header's count and every view of them) and the server's health (the failed banner,
	// polled: a stream here would hold one of the browser's six connections on every page).
	onMount(() => {
		const abort = new AbortController();
		void watchTerminals(abort.signal);
		void pollHealth(abort.signal);
		return () => abort.abort();
	});

	// A PR's diff (or a local review's) needs the whole window, split layout most of all.
	const wide = $derived((page.route.id?.startsWith('/pr/') || page.route.id === '/local/review' || page.route.id === '/local/terminal') ?? false);

	const links = [
		{ href: resolve('/overview'), label: 'Overview' },
		{ href: resolve('/queue'), label: 'Queue' },
		{ href: resolve('/local'), label: 'Local' },
		{ href: resolve('/goals'), label: 'Goals' },
		{ href: resolve('/chat'), label: 'Chat' },
		{ href: resolve('/'), label: 'Settings' }
	];
</script>

<!-- In the app, links to other sites open in the default browser (a no-op in a browser tab). -->
<svelte:window onclick={openExternal} />

<svelte:head>
	<link rel="icon" href={favicon} />
</svelte:head>

<!-- A PR page fills the window and scrolls inside its columns, under its pinned header. -->
<div class={wide ? 'flex h-dvh flex-col' : 'min-h-screen'}>
	<header class="border-b bg-card">
		<nav class="mx-auto flex items-center gap-6 px-6 py-3 {wide ? 'max-w-none' : 'max-w-5xl'}">
			<span class="flex items-center gap-2 font-semibold tracking-tight">
				<svg viewBox="0 0 64 64" class="size-6 text-[#e8590c]" aria-hidden="true"><path fill="currentColor" d="M5 23C9 17 16 14 25 14H59V27H43V31H37V41C37 45 45 45 47 49V56H17V49C19 45 27 45 27 41V31L12 29C8 28 5 26 5 23Z" /></svg>
				Anvil
			</span>
			{#each links as link (link.href)}
				<!-- The bold copy below, invisible, holds each link at its bold width: the current page moves nothing. -->
				<a
					href={link.href}
					data-label={link.label}
					class="inline-flex flex-col text-[length:var(--type-control)] text-muted-foreground after:invisible after:h-0 after:overflow-hidden after:font-medium after:content-[attr(data-label)] hover:text-foreground aria-[current=page]:font-medium aria-[current=page]:text-foreground"
					aria-current={page.url.pathname === link.href ? 'page' : undefined}>{link.label}</a
				>
			{/each}
			<span class="ml-auto flex items-center gap-4">
				<ModelQueue />
				<TerminalCount />
			</span>
		</nav>
	</header>
	{#if server.failed}
		<p role="alert" data-testid="server-failed" class="border-b bg-destructive/10 px-6 py-2 text-center text-destructive">
			Anvil's server stopped working: {server.failed}. Restart Anvil.
		</p>
	{/if}
	<div class="mx-auto px-6 {wide ? 'flex min-h-0 w-full max-w-none flex-1 flex-col pt-4' : 'max-w-5xl py-6'}">
		{@render children()}
	</div>
</div>
