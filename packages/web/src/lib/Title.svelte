<!-- A page's title, the only way one is set: every page has one. -->
<script lang="ts">
	import { browserAccess } from '#lib/access.svelte.ts';
	import { fullTitle } from '#lib/title.ts';

	let { page }: { page: string } = $props();
</script>

<svelte:head><title>{fullTitle(page, browserAccess.now?.name ?? '')}</title></svelte:head>
