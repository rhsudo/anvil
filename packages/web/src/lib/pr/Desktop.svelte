<!--
	A pull request's page on a computer (the donor's components/PrSummary.tsx): its header, its tabs, and the inspector
	beside Summary. Its behaviour is state.svelte.ts's. Every tab stays mounted while hidden, so its diffs and scroll
	survive a switch, as the donor keeps visited tabs.
-->
<script lang="ts">
	import Title from '#lib/Title.svelte';
	import PrSidebar from '#lib/PrSidebar.svelte';
	import ChangesTab from '#lib/ChangesTab.svelte';
	import CommitsTab from '#lib/CommitsTab.svelte';
	import ChecksTab from '#lib/ChecksTab.svelte';
	import GuideTab from '#lib/GuideTab.svelte';
	import ReviewTab from '#lib/ReviewTab.svelte';
	import { PRHeader, PRTabs, banner, bannerTone, btn } from '@anvil/design-system';
	import { assistant } from '#lib/mode.svelte.ts';
	import DesktopSummary from './DesktopSummary.svelte';
	import type { PrView } from './state.svelte.ts';

	let { view }: { view: PrView } = $props();

	const { p, prRef, detail, files, tab, queued } = $derived(view);
	const inspector = $derived(tab === 'summary');
</script>

<Title page={p ? `${p.title} · #${p.number}` : 'Pull request'} />

{#if !p}
	<div class="flex flex-col items-start gap-3 px-6 pt-4">
		{#if queued}<h1 class="m-0 text-[20px] font-semibold">{queued.title} <span class="font-normal text-muted-foreground">#{queued.number}</span></h1>{/if}
		{#if view.error}
			<p class="self-stretch rounded-md border border-[var(--ds-danger-border)] bg-[var(--ds-danger-bg)] px-3 py-2 text-[var(--ds-danger)]" role="alert">{view.error}</p>
		{:else}
			<p class="text-muted-foreground" role="status">{view.waiting}</p>
		{/if}
		{#if view.error || view.slow}<button type="button" class={btn()} onclick={view.retry}>Retry</button>{/if}
	</div>
{:else}
	<div class="flex h-full min-h-0 flex-col">
		<PRHeader
			pr={{ number: p.number, title: p.title, repo: p.repo, author: p.author, state: view.state, add: p.additions, del: p.deletions, files: files.length }}
			url={p.url}
		>
			{#snippet meta()}
				{#if detail?.updated}<span class="whitespace-nowrap" title={new Date(p.updatedAt).toLocaleString()}>{detail.updated}</span>{/if}
			{/snippet}
		</PRHeader>
		{#if detail?.baseCi}
			{@const ci = detail.baseCi}
			<p class="{banner} {bannerTone[ci.state === 'failure' ? 'danger' : 'warn']}" data-testid="base-ci" role="status">
				{#if ci.state === 'failure'}
					{ci.branch}'s CI is failing {ci.headIsMerge ? 'since this merged' : 'after later commits'}{#if ci.failingUrl}
						·
						<!-- eslint-disable-next-line svelte/no-navigation-without-resolve -- the failing job on Forgejo, not an app route -->
						<a href={ci.failingUrl} target="_blank" rel="noreferrer" class="underline underline-offset-3">Open the failing job ↗</a>{/if}
				{:else}
					{ci.branch}'s CI is running…
				{/if}
			</p>
		{/if}
		{#if detail?.diffWarning}
			<p class="{banner} {bannerTone.warn}" role="status">{detail.diffWarning}</p>
		{/if}
		<!-- A tab switch keeps the scroll and the focus (SvelteKit's `reset`, read from ancestors). -->
		<div data-sveltekit-reset="false">
			<PRTabs
				label="Pull request"
				value={tab}
				items={view.tabs}
			/>
		</div>

		<!-- The inspector (readiness, merge, reviewers) sits beside Summary only: Changes needs the width for the diff.
		     On the other tabs it stays mounted, hidden, so it keeps following the checks. Changes fills its column with
		     its own panes; the other tabs keep their margin. -->
		<div class="grid min-h-0 flex-1 {inspector ? 'grid-cols-[minmax(0,1fr)_var(--ds-inspector-w)]' : 'grid-cols-1'}">
			<div class="flex min-h-0 min-w-0 flex-col">
				<div class={tab === 'summary' ? 'flex min-h-0 flex-1 flex-col px-6 pt-4' : 'hidden'}>
					<DesktopSummary {view} />
				</div>

				<div class={tab === 'commits' ? 'flex min-h-0 flex-1 flex-col px-6 pt-4' : 'hidden'}>
					<CommitsTab {prRef} bind:count={view.commitCount} updatedAt={p.updatedAt} selected={view.commit} open={tab === 'commits'} onselect={(sha: string) => view.show('commits', sha)} />
				</div>

				<div class={tab === 'checks' ? 'flex min-h-0 flex-1 flex-col px-6 pt-4' : 'hidden'}>
					<ChecksTab {prRef} bind:tally={view.checksTally} updatedAt={p.updatedAt} selected={view.job} open={tab === 'checks'} onselect={(id: string) => view.show('checks', id)} />
				</div>

				{#if assistant()}
					<div class={tab === 'guide' ? 'flex min-h-0 flex-1 flex-col' : 'hidden'}>
						<GuideTab bind:mark={view.guideMark} {prRef} {files} />
					</div>
					<div class={tab === 'review' ? 'flex min-h-0 flex-1 flex-col px-3 pt-3' : 'hidden'}>
						<ReviewTab bind:mark={view.reviewMark} {prRef} open={tab === 'review'} onjump={view.findingAt} />
					</div>
				{/if}

				<div class={tab === 'changes' ? 'flex min-h-0 flex-1 flex-col' : 'hidden'}>
					<ChangesTab bind:this={view.changes} {prRef} {files} additions={p.additions} deletions={p.deletions} moved={view.moved} active={tab === 'changes'} onthread={view.openThread} />
				</div>
			</div>
			<div class={inspector ? 'grid min-h-0' : 'hidden'}>
				<PrSidebar {view} headSha={p.headSha} />
			</div>
		</div>
	</div>
{/if}
