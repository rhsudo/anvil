<!--
	The Overview on a phone: three parts, Today, Charts and Activity (`?part=`), which opens on the one used last. The
	repository and Refresh are in the top bar, for all three. Its behaviour is state.svelte.ts's.
-->
<script lang="ts">
	import { page as app } from '$app/state';
	import { resolve } from '$app/paths';
	import { Icon, PhoneRow, PhoneSections, PhoneSheet, phone, press } from '@anvil/design-system';
	import TopBar from '#lib/shell/TopBar.svelte';
	import Title from '#lib/Title.svelte';
	import PhoneActivity from './PhoneActivity.svelte';
	import PhoneCharts from './PhoneCharts.svelte';
	import PhoneToday from './PhoneToday.svelte';
	import type { OverviewPage } from './state.svelte.ts';

	let { page }: { page: OverviewPage } = $props();

	const PARTS = [
		{ id: 'today', label: 'Today' },
		{ id: 'charts', label: 'Charts' },
		{ id: 'activity', label: 'Activity' }
	].map((p) => ({ ...p, href: `${resolve('/overview')}?part=${p.id}` }));
	/** The part used last, kept in the browser. */
	const PART = 'anvil.phone.overview';
	const asked = $derived(app.url.searchParams.get('part') ?? localStorage.getItem(PART));
	const part = $derived(PARTS.find((p) => p.id === asked)?.id ?? 'today');
	$effect(() => localStorage.setItem(PART, part));

	let choosing = $state(false);
	const repo = $derived(page.repoOptions.find((o) => o.value === page.filter)?.label ?? page.filter);
	const sync = $derived(page.s?.sync);
</script>

<Title page="Overview" />
<TopBar sub={repo}>
	<button type="button" class={phone.iconBtn} aria-label="Repository: {repo}" aria-haspopup="dialog" onclick={() => (choosing = true)}><Icon name="filter" size={22} /></button>
	<button type="button" class={phone.iconBtn} aria-label="Refresh" onclick={press(page.refresh)}><Icon name="refresh" size={22} /></button>
</TopBar>

<div class="flex h-full min-h-0 flex-col">
	<!-- Changing the part keeps the focus (SvelteKit's `reset`, read from ancestors). -->
	<div class="flex-none" data-sveltekit-reset="false"><PhoneSections label="Overview" sections={PARTS} current={part} /></div>
	{#key part}
		<div class="min-h-0 flex-1 overflow-y-auto pb-6" data-testid="overview-{part}">
			<p class="px-4 pt-2 font-sans text-[13px] text-muted-foreground" aria-live="polite" data-testid="sync">
				{#if !page.s}Connecting…{:else if sync?.status === 'checking'}Checking Forgejo…{:else if !page.noForge}{sync?.message || sync?.freshness}{/if}
			</p>
			{#each page.errors as e (e.id)}<p role="alert" class="px-4 py-2 font-sans text-[14px] text-[var(--ds-danger)] [overflow-wrap:anywhere]">{e.text}</p>{/each}
			{#if part === 'today'}<PhoneToday {page} />{:else if part === 'charts'}<PhoneCharts charts={page.charts} />{:else}<PhoneActivity {page} />{/if}
		</div>
	{/key}
</div>

<PhoneSheet title="Repository" flush bind:open={choosing}>
	{#each page.repoOptions as o (o.value)}
		<PhoneRow
			one
			title={o.label}
			sub={o.value}
			onclick={() => {
				page.setRepo(o.value);
				choosing = false;
			}}
		>
			{#snippet right()}{#if o.value === page.filter}<span role="img" aria-label="Chosen"><Icon name="check" size={20} /></span>{/if}{/snippet}
		</PhoneRow>
	{/each}
</PhoneSheet>
