<script lang="ts">
	import '../app.css';
	import { onMount } from 'svelte';
	import { page } from '$app/state';
	import { resolve } from '$app/paths';
	import favicon from '#lib/assets/favicon.svg';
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

	const links = [
		{ href: resolve('/overview'), label: 'Overview' },
		{ href: resolve('/queue'), label: 'Queue' },
		{ href: resolve('/'), label: 'Settings' }
	];
</script>

<svelte:head>
	<link rel="icon" href={favicon} />
</svelte:head>

<div class="min-h-screen">
	<header class="border-b bg-card">
		<nav class="mx-auto flex max-w-5xl items-center gap-6 px-6 py-3">
			<span class="font-semibold tracking-tight">Anvil</span>
			{#each links as link (link.href)}
				<a
					href={link.href}
					class="text-[length:var(--type-control)] text-muted-foreground hover:text-foreground aria-[current=page]:font-medium aria-[current=page]:text-foreground"
					aria-current={page.url.pathname === link.href ? 'page' : undefined}>{link.label}</a
				>
			{/each}
		</nav>
	</header>
	<div class="mx-auto max-w-5xl px-6 py-6">
		{@render children()}
	</div>
</div>
