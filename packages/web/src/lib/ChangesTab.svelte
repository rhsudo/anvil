<!--
	The Changes tab on the desktop: the file tree beside the diffs, and the review keys. Shared by a PR's page and a local
	review (G14). Its behaviour is changes/state.svelte.ts's.
-->
<script lang="ts">
	import ChangesDiff from '#lib/ChangesDiff.svelte';
	import DiffFileHeader from '#lib/DiffFileHeader.svelte';
	import DiffLayoutBar from '#lib/DiffLayoutBar.svelte';
	import FileTree from '#lib/FileTree.svelte';
	import ReviewBar from '#lib/ReviewBar.svelte';
	import CommentComposer from '#lib/CommentComposer.svelte';
	import ThreadView from '#lib/ThreadView.svelte';
	import { placeOf } from '#lib/typed.ts';
	import { anchor, type Changes } from '#lib/changes/state.svelte.ts';
	import { comments, open, outdatedThreads, strayed, unfinishedOn } from '#lib/comments.svelte.ts';
	import { failedTicks, folded } from '#lib/review.svelte.ts';
	import { Button, PaneTitle, SearchField, btn } from '@anvil/design-system';
	import type { ReviewThread } from '../client/anvil/v1/pr_pb.ts';

	let {
		changes,
		additions,
		deletions,
		active,
		onthread
	}: {
		changes: Changes;
		additions: number;
		deletions: number;
		/** The tab is showing: the review keys apply. */
		active: boolean;
		onthread?: (t: ReviewThread) => void;
	} = $props();

	const { prRef, files, moved, shown, listed, at, oneFile, jump } = $derived(changes);

	// Review keys walk files, in the order they show: `v` marks the file being read Viewed (it folds) and goes to the
	// next unviewed one. Symbols are for finding your way (the tree and the outline jump to them); they are not ticked.
	function onkeydown(e: KeyboardEvent) {
		const target = e.target as HTMLElement | null;
		if (!active) return;
		if (e.ctrlKey || e.metaKey || e.altKey || target?.closest('input, textarea, select, [contenteditable]')) return;
		if (!shown.length) return;
		if (e.key === 'v') changes.toggleRead();
		else if (e.key === 'V') changes.undo();
		else if (e.key === 'n') changes.walk(1);
		else if (e.key === 'N') changes.walk(-1);
		else return;
		e.preventDefault();
	}

	// The files pane: its width dragged at its right edge, or hidden; both kept in the browser.
	const TREE_W = 'anvil.files.width';
	const TREE_HIDDEN = 'anvil.files.hidden';
	let treeW = $state(Number(globalThis.localStorage?.getItem(TREE_W)) || 232);
	let treeHidden = $state(globalThis.localStorage?.getItem(TREE_HIDDEN) === '1');
	function setTreeHidden(hidden: boolean) {
		treeHidden = hidden;
		localStorage.setItem(TREE_HIDDEN, hidden ? '1' : '0');
	}
	function resizeTree(e: PointerEvent) {
		const start = e.clientX;
		const from = treeW;
		const move = (m: PointerEvent) => (treeW = Math.min(Math.max(from + m.clientX - start, 160), innerWidth * 0.5));
		const up = () => {
			removeEventListener('pointermove', move);
			removeEventListener('pointerup', up);
			localStorage.setItem(TREE_W, String(Math.round(treeW)));
		};
		addEventListener('pointermove', move);
		addEventListener('pointerup', up);
		e.preventDefault();
	}
</script>

<svelte:window {onkeydown} />

<!-- Two panes, as the design system's PR screen: the tree with its search, and the diffs under a title that holds the
     review and the layout. Below the titles, the tree and the diffs scroll apart. -->
<div class="grid min-h-0 flex-1" style:grid-template-columns={treeHidden ? 'minmax(0,1fr)' : `${treeW}px 1px minmax(0,1fr)`}>
	<aside class="flex min-h-0 flex-col {treeHidden ? 'hidden' : ''}" aria-label="Files">
		<!-- While a filter is set or only what changed is listed, how many of the files show ("1/4"). -->
		<!-- Both titles 36px, so the Diff title's buttons clear its lines and the two stay level. -->
		<div class="contents [&>*]:h-9">
		<PaneTitle title="Files" count={changes.filter.trim() || changes.only ? `${shown.length}/${files.length}` : files.length}>
			<button type="button" class="ml-auto grid size-5 place-content-center rounded text-muted-foreground hover:bg-muted hover:text-foreground" aria-label="Hide files" title="Hide files" onclick={() => setTreeHidden(true)}>
				<svg class="size-3.5" viewBox="0 0 16 16" fill="none" stroke="currentColor" stroke-width="1.5" aria-hidden="true"><path d="m10 4-4 4 4 4" /></svg>
			</button>
		</PaneTitle>
		</div>
		<div class="flex min-h-0 flex-1 flex-col gap-2 p-2">
			<SearchField label="Find a file" placeholder="Find a file" width="100%" bind:value={changes.filter} />
			{#if shown.length}
				<FileTree tree={changes.tree} {prRef} files={shown} onjump={jump} />
			{:else}
				<p class="px-2 py-1 text-[length:var(--type-caption)] text-muted-foreground">No files match.</p>
			{/if}
			{#each failedTicks() as t (t.id + t.path)}
				<p role="alert" class="text-[length:var(--type-caption)] text-[var(--ds-danger)]">Viewed not saved: {t.error}</p>
			{/each}
		</div>
	</aside>
	{#if !treeHidden}
		<!-- The divider, with a wider grip to drag the files pane's width. -->
		<div class="relative bg-border">
			<div class="absolute inset-y-0 -left-1 z-10 w-2 cursor-col-resize" onpointerdown={resizeTree} title="Drag to resize" aria-hidden="true"></div>
		</div>
	{/if}
	<div class="flex min-h-0 min-w-0 flex-col">
		<div class="contents [&>*]:h-9">
		<PaneTitle title="Diff">
			{#snippet lead()}
				{#if treeHidden}
				<button type="button" class="-ml-1 grid size-5 place-content-center rounded text-muted-foreground hover:bg-muted hover:text-foreground" aria-label="Show files" title="Show files" onclick={() => setTreeHidden(false)}>
					<svg class="size-3.5" viewBox="0 0 16 16" fill="none" stroke="currentColor" stroke-width="1.5" aria-hidden="true"><path d="m6 4 4 4-4 4" /></svg>
				</button>
				{/if}
			{/snippet}
			<!-- The title's caps stop here: the review form and the menus read as text. -->
			<div class="flex items-center gap-1.5 font-sans text-[length:var(--type-control)] font-normal normal-case tracking-normal text-foreground">
				<span class="mr-1 font-mono text-[11px] text-muted-foreground" data-testid="diff-totals"
					>{files.length} {files.length === 1 ? 'file' : 'files'} · <span class="text-[color:var(--code-added)]">+{additions}</span>
					<span class="text-[color:var(--code-deleted)]">−{deletions}</span></span
				>
				{#if !prRef.local || prRef.index}<ReviewBar finish={changes.finish} />{/if}<DiffLayoutBar of={{ prRef, files, cameBack: changes.came, jump }} />
				<Button pressed={oneFile} title="Show one file at a time, with Previous and Next under it" onclick={() => changes.setOneFile(!oneFile)}>One file</Button>
			</div>
		</PaneTitle>
		</div>
		{#if comments.unfinished.length}
			<div class="flex shrink-0 flex-wrap items-center gap-x-2 gap-y-1 border-b border-border px-3 py-1.5 text-[length:var(--type-caption)] text-muted-foreground" data-testid="unfinished">
				Not finished:
				{#each comments.unfinished as c (placeOf(c))}<button
						type="button"
						class={btn('ghost')}
						title={c.body}
						onclick={() => {
							open(c);
							void jump(c.path, { side: c.side, line: c.startLine || c.line, end: c.line });
						}}>{unfinishedOn(c)}</button
					>{/each}
			</div>
		{/if}
		{#if changes.since}
			<div class="flex shrink-0 items-center gap-2 border-b border-border px-3 py-1.5 text-[length:var(--type-caption)] text-muted-foreground" data-testid="since-read">
				<span role="status">{changes.since.text}</span>
				{#if changes.only || changes.since.paths.length}<button type="button" class={btn('ghost')} aria-pressed={!!changes.only} onclick={changes.toggleOnly}>Show only these</button>{/if}
			</div>
		{/if}
		{#if strayed()}<div class="shrink-0 border-b border-border p-3"><CommentComposer /></div>{/if}
		{#if comments.showOutdated && outdatedThreads().length}
			<div class="flex max-h-[40vh] shrink-0 flex-col gap-2 overflow-y-auto border-b border-border p-3" data-testid="outdated-threads">
				{#each outdatedThreads() as t (t.id)}<ThreadView thread={t} onopen={() => onthread?.({ ...t, outdated: false })} />{/each}
			</div>
		{/if}
		<div class="flex min-h-0 min-w-0 flex-1 flex-col gap-4 overflow-y-auto" bind:this={changes.scroller} data-testid="diff-scroller">
			{#each listed as f (f.path)}
				<section id={anchor(f.path)} class="scroll-mt-3 overflow-clip border border-black/40" aria-label={f.path}>
					<DiffFileHeader {prRef} file={f} />
					{#if !folded(f.path, f.viewed)}
						<ChangesDiff {prRef} file={f} moves={moved} cameBack={changes.cameBack(f.path)} onjump={jump} />
					{/if}
				</section>
			{/each}
			{#if oneFile && shown.length}
				<!-- Under the file: back and forth through the files in order, stopping at either end. -->
				<nav class="flex items-center gap-3 px-3 pb-4" aria-label="Files, one at a time" data-testid="file-steps">
					<button type="button" class="{btn()} min-w-0 max-w-[40%]" disabled={at === 0} onclick={() => changes.step(-1)}>
						<span class="truncate">‹ {shown[at - 1]?.path.split('/').pop() ?? 'Previous'}</span>
					</button>
					<span class="mx-auto font-mono text-[11px] text-muted-foreground">{at + 1} / {shown.length}</span>
					<button type="button" class="{btn()} min-w-0 max-w-[40%]" disabled={at === shown.length - 1} onclick={() => changes.step(1)}>
						<span class="truncate">{shown[at + 1]?.path.split('/').pop() ?? 'Next'} ›</span>
					</button>
				</nav>
			{/if}
		</div>
	</div>
</div>
