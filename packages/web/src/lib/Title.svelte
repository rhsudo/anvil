<!-- A page's title, the only way one is set: every page has one. -->
<script lang="ts">
	import { browserAccess } from '#lib/access.svelte.ts';
	import { fullTitle } from '#lib/title.ts';
	import { pageTitle } from '#lib/title.svelte.ts';

	let { page }: { page: string } = $props();

	$effect(() => {
		const mine = (pageTitle.now = page);
		// The next page's title may already be set.
		return () => {
			if (pageTitle.now === mine) pageTitle.now = '';
		};
	});
</script>

<svelte:head><title>{fullTitle(page, browserAccess.now?.name ?? '')}</title></svelte:head>
