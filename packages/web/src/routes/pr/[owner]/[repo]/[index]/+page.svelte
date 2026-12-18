<script lang="ts">
	// A Forgejo PR's page (`PrPage`), by owner, repository and number.
	import { page } from '$app/state';
	import { resolve } from '$app/paths';
	import PrPage from '#lib/PrPage.svelte';

	// Keyed by a string, so a tab switch (same PR, new query) keeps the same object and nothing reloads.
	const prKey = $derived(JSON.stringify([page.params.owner ?? '', page.params.repo ?? '', page.params.index ?? '']));
	const prRef = $derived.by(() => {
		const [owner, repo, index] = JSON.parse(prKey) as string[];
		return { owner, repo, index: Number(index) };
	});
	const href = $derived(`${resolve('/pr/[owner]/[repo]/[index]', { owner: prRef.owner, repo: prRef.repo, index: String(prRef.index) })}?`);
</script>

<PrPage {prRef} {href} />
