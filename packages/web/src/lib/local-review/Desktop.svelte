<!--
	A local review on a computer: what it compares in the header, the tabs a pull request has, and the Workbench; its sessions
	are in the terminal dock beside it. Its behaviour is state.svelte.ts's.
-->
<script lang="ts">
	import Title from '#lib/Title.svelte';
	import { Banner, PRTabs, SelectField, Spinner, toolbar, toolbarSpacer, toolbarTitle } from '@anvil/design-system';
	import ChangesTab from '#lib/ChangesTab.svelte';
	import DiffSkeleton from '#lib/DiffSkeleton.svelte';
	import CommitsTab from '#lib/CommitsTab.svelte';
	import ChecksTab from '#lib/ChecksTab.svelte';
	import GuideTab from '#lib/GuideTab.svelte';
	import { assistant } from '#lib/mode.svelte.ts';
	import { folderName } from '#lib/terminals.svelte.ts';
	import ReviewTab from '#lib/ReviewTab.svelte';
	import WorkbenchPane from '#lib/WorkbenchPane.svelte';
	import type { LocalReview } from './state.svelte.ts';

	let { view }: { view: LocalReview } = $props();

	const { prRef, workspace, detail, p, files, tab, mode, href, go, updatedAt } = $derived(view);

	/** The workbench mounts on first view and then stays, hidden: leaving the sub-tab must not reload it. */
	let workbenchShown = $state(false);
	$effect(() => {
		if (tab === 'workbench') workbenchShown = true;
	});
	/** A finding from the Review tab: Changes, at its lines. */
	async function findingAt(path: string, start: number, end: number) {
		await go({ tab: 'changes' });
		await view.changes.jump(path, { side: 'after', line: start, end });
	}
</script>

<!-- Its tab's name too: "branch · folder". -->
<Title page={view.branch ? `${view.branch} · ${folderName(workspace.path)}` : 'Local review'} />

<div class="grid h-full min-h-0 grid-cols-[minmax(0,1fr)]">
	<div class="flex min-h-0 min-w-0 flex-col">
		<div class={toolbar}>
			<h1 class={toolbarTitle} data-testid="local-title">{view.title}</h1>
			<span class={toolbarSpacer}></span>
			<div class="flex items-center gap-2 font-sans text-[12px]">
				<span class="text-muted-foreground">Compare</span>
				<SelectField
					compact
					ariaLabel="Compare mode"
					value={workspace.mode}
					options={view.modes}
					onchange={(v: string) => view.compare({ mode: v })}
				/>
			</div>
			{#if mode?.usesBase}
				<div class="flex max-w-64 items-center gap-2 font-sans text-[12px]">
					<span class="text-muted-foreground">against</span>
					<SelectField compact ariaLabel="Base" value={workspace.base} options={view.baseOptions} onchange={(v: string) => view.compare({ base: v })} />
				</div>
			{/if}
		</div>
		<p class="m-0 truncate border-b border-[var(--ds-line)] px-4 py-1.5 font-mono text-[12px] text-muted-foreground">
			{workspace.path}{#if mode} · {mode.description}{/if}
		</p>

		{#if view.changedOnDisk}
			<Banner tone="warn" icon="alert">
				Files changed on disk.
				<button type="button" class="underline underline-offset-3" onclick={view.refresh}>Refresh</button>
			</Banner>
		{/if}

		{#if view.error}
			<Banner tone="danger" icon="alert">{view.error}</Banner>
		{:else}
			{#if detail?.diffWarning}
				<Banner tone="warn" icon="alert">{detail.diffWarning}</Banner>
			{/if}
			<!-- A tab switch keeps the scroll and the focus (SvelteKit's `reset`, read from ancestors). -->
			<div data-sveltekit-reset="false">
				<PRTabs
					label="Local review"
					value={tab}
					items={[
						{ id: 'changes', label: 'Changes', count: files.length, href: href({ tab: '' }) },
						{ id: 'commits', label: 'Commits', count: view.commitCount || '', href: href({ tab: 'commits' }) },
						// Quiet mode: no AI tab; what they wrote stays on the server and shows again in Assistant mode.
						...(assistant()
							? [
									{ id: 'guide', label: 'Guide', href: href({ tab: 'guide' }), ...view.guide.mark },
									{ id: 'review', label: 'Review', href: href({ tab: 'review' }), ...view.aiReview.mark }
								]
							: []),
						// Checks run only when the reader presses Run: no AI, so not hidden in Quiet mode.
						{ id: 'checks', label: 'Checks', count: view.checksTally, href: href({ tab: 'checks' }) },
						{ id: 'workbench', label: 'Workbench', href: href({ tab: 'workbench' }) }
					]}
				/>
			</div>

			{#if workbenchShown && workspace.path}
				<div class={tab === 'workbench' ? 'flex min-h-0 flex-1 flex-col' : 'hidden'}>
					<WorkbenchPane folder={workspace.path} />
				</div>
			{/if}
			<!-- Changes fills the column with its own panes; the other tabs keep their margin. -->
			<div class={tab === 'changes' ? 'flex min-h-0 flex-1 flex-col' : 'hidden'}>
				{#if !p}
					<DiffSkeleton label="Reading the checkout" />
				{:else if files.length}
					<ChangesTab changes={view.changes} additions={p.additions} deletions={p.deletions} active={tab === 'changes'} />
				{:else}
					<p class="px-6 pt-4 text-muted-foreground">Nothing to compare: {mode?.label ?? 'this mode'} has no changes.</p>
				{/if}
			</div>
			<!-- The other tabs read the checkout too: they wait for it. -->
			{#if !p}
				{#if tab !== 'changes' && tab !== 'workbench'}<p class="flex items-center gap-2 px-6 pt-4 text-muted-foreground" role="status"><Spinner label="Reading the checkout" />Reading the checkout…</p>{/if}
			{:else}
				<div class={tab === 'commits' ? 'flex min-h-0 flex-1 flex-col px-6 pt-4' : 'hidden'}>
					<CommitsTab {prRef} bind:count={view.commitCount} {updatedAt} selected={view.commit} open={tab === 'commits'} onselect={(sha: string) => go({ tab: 'commits', commit: sha })} />
				</div>
				<div class={tab === 'checks' ? 'flex min-h-0 flex-1 flex-col px-6 pt-4' : 'hidden'}>
					<ChecksTab {prRef} bind:tally={view.checksTally} {updatedAt} selected={view.job} open={tab === 'checks'} onselect={(id: string) => go({ tab: 'checks', job: id })} />
				</div>
				{#if assistant()}
					<div class={tab === 'guide' ? 'flex min-h-0 flex-1 flex-col' : 'hidden'}>
						<GuideTab guide={view.guide} />
					</div>
					<div class={tab === 'review' ? 'flex min-h-0 flex-1 flex-col px-3 pt-3' : 'hidden'}>
						<ReviewTab review={view.aiReview} onjump={findingAt} />
					</div>
				{/if}
			{/if}
		{/if}
	</div>
</div>
