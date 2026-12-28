<!--
	A pull request on a phone: its name and counts in the top bar, its tabs as a row that scrolls, and the tab that shows.
	Only that one is mounted, so the others hold no stream. Its behaviour is state.svelte.ts's.
-->
<script lang="ts">
	import { untrack } from 'svelte';
	import { Icon, PhoneSections, bannerTone, phone } from '@anvil/design-system';
	import { assistant } from '#lib/mode.svelte.ts';
	import TopBar from '#lib/shell/TopBar.svelte';
	import Title from '#lib/Title.svelte';
	import PhoneReview from '#lib/ai-review/PhoneReview.svelte';
	import PhoneChecks from '#lib/checks/PhoneChecks.svelte';
	import PhoneCommits from '#lib/commits/PhoneCommits.svelte';
	import PhoneGuide from '#lib/guide/PhoneGuide.svelte';
	import PhoneComposer from '#lib/PhoneComposer.svelte';
	import PhoneChanges from '#lib/changes/PhoneChanges.svelte';
	import PhoneActions from './PhoneActions.svelte';
	import PhoneSummary from './PhoneSummary.svelte';
	import type { PrView } from './state.svelte.ts';

	let { view }: { view: PrView } = $props();

	const { p, detail, files, tab, queued } = $derived(view);

	let menu = $state(false);
	/** One file of Changes is open, one commit, one check or one section of the guide: it has the screen, and a top bar of its own. */
	const reading = $derived(tab === 'changes' ? !!view.changes.open : tab === 'commits' ? !!view.commit : tab === 'checks' ? !!view.job : !!view.section);

	// The tabs' marks, read again when a tab is left and when the page comes back to the front.
	$effect(() => {
		void [view.prRef, tab, assistant()];
		if (view.loaded) untrack(() => view.readMarks());
	});

	const banner = 'flex-none border-b border-border px-4 py-2.5 font-sans text-[14px] leading-[1.4] [overflow-wrap:anywhere]';
</script>

<svelte:document onvisibilitychange={() => document.visibilityState === 'visible' && view.loaded && view.readMarks()} />

{#if !p}
	<Title page={queued ? `${queued.title} · #${queued.number}` : 'Pull request'} />
	<div class="flex flex-col gap-3 p-4 font-sans text-[15px]">
		{#if view.error}
			<p class="text-[var(--ds-danger)] [overflow-wrap:anywhere]" role="alert">{view.error}</p>
		{:else}
			<p class="text-muted-foreground" role="status">{view.waiting}</p>
		{/if}
		{#if view.error || view.slow}<button type="button" class={phone.btn()} onclick={view.retry}>Retry</button>{/if}
	</div>
{:else}
	<Title page="{p.title} · #{p.number}" />
	{#if !reading}<TopBar sub="{view.state} · {p.repo} · +{p.additions} −{p.deletions} · {files.length} {files.length === 1 ? 'file' : 'files'}">
		<button type="button" class={phone.iconBtn} aria-label="More actions" aria-haspopup="dialog" onclick={() => (menu = true)}><Icon name="more" size={22} /></button>
	</TopBar>{/if}
	<div class="flex h-full min-h-0 flex-col">
		{#if !reading}
		<!-- A tab switch keeps the focus (SvelteKit's `reset`, read from ancestors). -->
		<div class="flex-none" data-sveltekit-reset="false"><PhoneSections label="Pull request" sections={view.tabs} current={tab} /></div>
		{#if detail?.baseCi}
			{@const ci = detail.baseCi}
			<p class="{banner} {bannerTone[ci.state === 'failure' ? 'danger' : 'warn']}" data-testid="base-ci" role="status">
				{#if ci.state === 'failure'}
					{ci.branch}'s CI is failing {ci.headIsMerge ? 'since this merged' : 'after later commits'}.
					{#if ci.failingUrl}
						<!-- eslint-disable-next-line svelte/no-navigation-without-resolve -- the failing job on Forgejo, not an app route -->
						<a href={ci.failingUrl} target="_blank" rel="noreferrer" class="flex min-h-11 items-center underline underline-offset-3">Open the failing job ↗</a>
					{/if}
				{:else}
					{ci.branch}'s CI is running…
				{/if}
			</p>
		{/if}
		{#if detail?.diffWarning}<p class="{banner} {bannerTone.warn}" role="status">{detail.diffWarning}</p>{/if}
		{/if}
		{#if tab === 'changes'}
			<PhoneChanges changes={view.changes} reread={view.reread} />
		{:else if tab === 'commits'}
			<PhoneCommits {view} />
		{:else if tab === 'checks'}
			<PhoneChecks {view} />
		{:else if tab === 'guide'}
			<PhoneGuide {view} />
		{:else if tab === 'review'}
			<PhoneReview {view} />
		{:else}
			<PhoneSummary {view} />
		{/if}
		<PhoneActions {view} foot={tab === 'summary'} bind:menu />
		<PhoneComposer />
	</div>
{/if}
