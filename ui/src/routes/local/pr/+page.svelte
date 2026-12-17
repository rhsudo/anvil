<script lang="ts">
	// A Local PR's page (`PrPage`): a head and a base branch of a repository on this machine, by its main checkout's
	// folder and number (`?path=…&n=1`). Needs no Forgejo sign-in.
	import { page } from '$app/state';
	import { resolve } from '$app/paths';
	import PrPage from '#lib/PrPage.svelte';

	// Keyed by a string, so a tab switch (same PR, new query) keeps the same object and nothing reloads.
	const prKey = $derived(JSON.stringify([page.url.searchParams.get('path') ?? '', page.url.searchParams.get('n') ?? '']));
	const prRef = $derived.by(() => {
		const [path, n] = JSON.parse(prKey) as string[];
		return { owner: '', repo: '', index: Number(n), local: { path, mode: '', base: '' } };
	});
	const href = $derived(`${resolve('/local/pr')}?${new URLSearchParams({ path: prRef.local.path, n: String(prRef.index) })}&`);
</script>

<PrPage {prRef} {href} />
