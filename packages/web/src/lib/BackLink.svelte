<!--
	The breadcrumb bar's way back: the page this tab came from, by name and at its exact address; with none (opened
	fresh, a new tab), the list the page belongs to.
-->
<script lang="ts">
	import { resolve } from '$app/paths';
	import { tabs } from './tabs.svelte.ts';
	import { pageName } from './tabs.ts';

	let { list }: { list: '/issues' | '/goals' } = $props();

	const from = $derived(tabs.list.find((t) => t.id === tabs.active)?.trail?.at(-1) ?? { url: resolve(list), name: pageName(list) });
</script>

<!-- eslint-disable-next-line svelte/no-navigation-without-resolve -- a path of this app, kept by the tab -->
<a class="max-w-[240px] truncate text-[13px] text-muted-foreground hover:text-foreground" href={from.url} title={from.name}>← {from.name}</a>
