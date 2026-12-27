<script lang="ts">
	// A Local PR's page (lib/pr): a head and a base branch of a repository on this machine, by its main checkout's
	// folder and number (`?path=…&n=1`). Needs no Forgejo sign-in.
	import { page } from '$app/state';
	import { resolve } from '$app/paths';
	import { phoneWindow } from '#lib/phone.svelte.ts';
	import Desktop from '#lib/pr/Desktop.svelte';
	import Phone from '#lib/pr/Phone.svelte';
	import { PrView } from '#lib/pr/state.svelte.ts';

	// Keyed by a string, so a tab switch (same PR, new query) keeps the same object and nothing reloads.
	const prKey = $derived(JSON.stringify([page.url.searchParams.get('path') ?? '', page.url.searchParams.get('n') ?? '']));
	const prRef = $derived.by(() => {
		const [path, n] = JSON.parse(prKey) as string[];
		return { owner: '', repo: '', index: Number(n), local: { path, mode: '', base: '' } };
	});
	const href = $derived(`${resolve('/local/pr')}?${new URLSearchParams({ path: prRef.local.path, n: String(prRef.index) })}&`);

	const view = new PrView(() => ({ prRef, href }));
</script>

{#if phoneWindow()}<Phone {view} />{:else}<Desktop {view} />{/if}
