<!--
	A local review on a phone: what it compares in the top bar and its sheet, then a pull request's tabs without Summary, and
	the tab that shows. VS Code stays on the desktop. Its behaviour is state.svelte.ts's.
-->
<script lang="ts">
	import { Icon, PhoneSections, PhoneSelect, PhoneSheet, bannerTone, phone } from '@anvil/design-system';
	import PhoneReview from '#lib/ai-review/PhoneReview.svelte';
	import PhoneChanges from '#lib/changes/PhoneChanges.svelte';
	import PhoneChecks from '#lib/checks/PhoneChecks.svelte';
	import PhoneCommits from '#lib/commits/PhoneCommits.svelte';
	import PhoneGuide from '#lib/guide/PhoneGuide.svelte';
	import PhoneComposer from '#lib/PhoneComposer.svelte';
	import TopBar from '#lib/shell/TopBar.svelte';
	import { folderName } from '#lib/terminals.svelte.ts';
	import Title from '#lib/Title.svelte';
	import type { LocalReview } from './state.svelte.ts';

	let { view }: { view: LocalReview } = $props();

	const { p, detail, files, tab, reading, workspace, mode } = $derived(view);

	let comparing = $state(false);
	const banner = 'flex-none border-b border-border px-4 py-2.5 font-sans text-[14px] leading-[1.4] [overflow-wrap:anywhere]';
</script>

<Title page={view.title} />
{#if !reading}
	<TopBar sub={[folderName(workspace.path), mode?.label, p && `+${p.additions} −${p.deletions} · ${files.length} ${files.length === 1 ? 'file' : 'files'}`].filter(Boolean).join(' · ')}>
		<button type="button" class={phone.iconBtn} aria-label="What it compares" aria-haspopup="dialog" onclick={() => (comparing = true)}><Icon name="filter" size={20} /></button>
	</TopBar>
{/if}
<div class="flex h-full min-h-0 flex-col">
	{#if !reading && !view.error}
		<!-- A tab switch keeps the focus (SvelteKit's `reset`, read from ancestors). -->
		<div class="flex-none" data-sveltekit-reset="false"><PhoneSections label="Local review" sections={view.tabs} current={tab} /></div>
	{/if}
	{#if view.changedOnDisk}
		<div class="{banner} {bannerTone.warn} flex items-center gap-3" role="status">
			<p class="min-w-0 flex-1">Files changed on disk.</p>
			<button type="button" class={phone.btn('default', true)} onclick={view.refresh}>Refresh</button>
		</div>
	{/if}
	{#if !reading && detail?.diffWarning}<p class="{banner} {bannerTone.warn}" role="status">{detail.diffWarning}</p>{/if}
	{#if view.error}
		<div class="flex flex-col gap-3 p-4 font-sans text-[15px]">
			<p class="text-[var(--ds-danger)] [overflow-wrap:anywhere]" role="alert">{view.error}</p>
			<button type="button" class={phone.btn()} onclick={view.refresh}>Retry</button>
		</div>
	{:else if !p}
		<p class="p-4 font-sans text-[15px] text-muted-foreground" role="status">Reading the checkout…</p>
	{:else if tab === 'commits'}
		<PhoneCommits {view} />
	{:else if tab === 'checks'}
		<PhoneChecks {view} />
	{:else if tab === 'guide'}
		<PhoneGuide {view} />
	{:else if tab === 'review'}
		<PhoneReview {view} />
	{:else if files.length}
		<PhoneChanges changes={view.changes} />
	{:else}
		<p class="p-4 font-sans text-[15px] text-muted-foreground">Nothing to compare: {mode?.label ?? 'this mode'} has no changes.</p>
	{/if}
	<PhoneComposer />
</div>

<PhoneSheet title="What it compares" flush bind:open={comparing}>
	<div class={phone.fields}>
		<PhoneSelect label="Compare" help={mode?.description} value={workspace.mode} options={view.modes} onchange={(v: string) => view.compare({ mode: v })} />
		{#if mode?.usesBase}
			<PhoneSelect label="Against" value={workspace.base} options={view.baseOptions} onchange={(v: string) => view.compare({ base: v })} />
		{/if}
	</div>
	<p class="px-4 pt-3 font-mono text-[13px] text-muted-foreground [overflow-wrap:anywhere]">{workspace.path}</p>
</PhoneSheet>
