<!--
	A page that failed to load or render, inside the app's shell: what happened in words, and a way on (Reload, the
	inbox). Most often the server stopped or restarted under an open page (the status bar says so too); then the page
	says that instead of a bare status code.
-->
<script lang="ts">
	import Title from '#lib/Title.svelte';
	import { page } from '$app/state';
	import { resolve } from '$app/paths';
	import { btn, EmptyState } from '@anvil/design-system';
	import { server } from '#lib/health.svelte.ts';
	import { unreachable } from '#lib/health.ts';

	const away = $derived(!!server.failed || unreachable(server));
	// SvelteKit's own words for an unexpected error say nothing the status doesn't.
	const detail = $derived(page.error?.message && page.error.message !== 'Internal Error' ? page.error.message : '');
	const words = $derived(
		page.status === 404
			? { title: 'No page here', text: `Nothing in Anvil lives at ${page.url.pathname}.` }
			: away
				? { title: "Anvil's server isn't answering", text: 'It may be restarting. Reload once the status bar says server ok.' }
				: { title: 'This page hit an error', text: detail || 'Reload to try again. If it happens again, the server log says why.' }
	);
</script>

<Title page={words.title} />

<div class="grid h-full place-items-center p-10" data-testid="error-page">
	<div class="flex max-w-[520px] flex-col items-center gap-2 text-center">
		<p class="m-0 font-mono text-[13px] text-muted-foreground">{page.status}</p>
		<EmptyState title={words.title} text={words.text}>
			<div class="flex justify-center gap-2">
				<button type="button" class={btn('primary')} onclick={() => location.reload()}>Reload</button>
				<a class={btn()} href={resolve('/inbox')}>Go to the inbox</a>
			</div>
		</EmptyState>
	</div>
</div>
