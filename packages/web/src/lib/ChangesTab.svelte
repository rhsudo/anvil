<!--
	The Changes tab (the donor's PrChangesView): the file tree beside the diffs, each file folding once Viewed, and the
	review keys. Shared by a PR's page and a local review (G14), which differ only in the ref they read through.
-->
<script lang="ts">
	import { tick as rendered } from 'svelte';
	import ChangesDiff from '#lib/ChangesDiff.svelte';
	import DiffFileHeader from '#lib/DiffFileHeader.svelte';
	import DiffLayoutBar from '#lib/DiffLayoutBar.svelte';
	import FileTree from '#lib/FileTree.svelte';
	import ReviewBar from '#lib/ReviewBar.svelte';
	import ThreadView from '#lib/ThreadView.svelte';
	import { toggleQuiet } from '#lib/diff.svelte.ts';
	import { markJump } from '#lib/here.ts';
	import { comments, outdatedThreads } from '#lib/comments.svelte.ts';
	import { failedTicks, fileViewed, folded, tick, unfold, type Place, type PrRef } from '#lib/review.svelte.ts';
	import { Button, PaneTitle, SearchField, btn } from '@anvil/design-system';
	import type { PrFile, ReviewThread } from '../client/anvil/v1/pr_pb.ts';

	let {
		prRef,
		files,
		additions,
		deletions,
		moved,
		active,
		onthread
	}: {
		prRef: PrRef;
		files: PrFile[];
		additions: number;
		deletions: number;
		/** The moves are matched: each file asks again for its notes. */
		moved: boolean;
		/** The tab is showing: the review keys apply. */
		active: boolean;
		onthread?: (t: ReviewThread) => void;
	} = $props();

	let filter = $state('');
	const shown = $derived(files.filter((f) => f.path.toLowerCase().includes(filter.trim().toLowerCase())));
	const anchor = (path: string) => `file-${encodeURIComponent(path)}`;

	// Review keys walk files, in the order they show: `v` marks the file being read Viewed (it folds) and goes to the
	// next unviewed one. Symbols are for finding your way (the tree and the outline jump to them); they are not ticked.
	let cursor = $state<string>();

	// One file at a time (as GitLab offers): only the file being read shows, with Previous / Next under it. Kept in the
	// browser. The tree, a finding and the review keys go to a file the same way: they make it the one shown.
	const ONE = 'anvil.changes.oneFile';
	let oneFile = $state(globalThis.localStorage?.getItem(ONE) === '1');
	function setOneFile(on: boolean) {
		oneFile = on;
		localStorage.setItem(ONE, on ? '1' : '');
	}
	const at = $derived(Math.max(0, shown.findIndex((f) => f.path === cursor)));
	const listed = $derived(oneFile ? shown.slice(at, at + 1) : shown);
	async function step(dir: 1 | -1) {
		const next = shown[at + dir];
		if (!next) return;
		cursor = next.path;
		await rendered();
		scroller?.scrollTo({ top: 0 });
	}
	/** The diffs' own scroll box: what "the top of the screen" means for the file being read. */
	let scroller = $state<HTMLElement>();
	let stack: string[] = [];
	const done = (path: string) => fileViewed(path, files.find((f) => f.path === path)?.viewed);
	const mark = (path: string, viewed: boolean) => tick(prRef, [path], [], viewed);

	/** Goes to a file, or to one of its symbols (a folded file opens first), and marks the place. */
	export async function jump(path: string, row?: Place) {
		cursor = path;
		if (oneFile) await rendered();
		if (row && folded(path, files.find((f) => f.path === path)?.viewed)) {
			unfold(path);
			await rendered();
		}
		const section = document.getElementById(anchor(path));
		if (!section) return;
		// shortcut: a removed symbol (old side) or one inside a hidden gap scrolls to its file; revealing it comes later.
		if (row && row.side === 'after' && markJump(section, row.line, Math.max(row.line, row.end))) return;
		section.scrollIntoView({ block: 'start' });
	}

	/** Forgets the place being read (another PR or review opened). */
	export function reset() {
		cursor = undefined;
		stack = [];
	}

	/** The file being read: the last one gone to, else the one at the top of the screen. */
	function current(all: string[]): number {
		const at = cursor ? all.indexOf(cursor) : -1;
		if (at >= 0) return at;
		const edge = (scroller?.getBoundingClientRect().top ?? 0) + 40;
		const top = all.findIndex((path) => (document.getElementById(anchor(path))?.getBoundingClientRect().bottom ?? 0) > edge);
		return Math.max(top, 0);
	}

	/** The next unviewed file from `from`, in `dir`, wrapping; none when every file is viewed. */
	function unviewed(all: string[], from: number, dir: 1 | -1): string | undefined {
		for (let i = 1; i <= all.length; i++) {
			const path = all[(from + dir * i + all.length * i) % all.length];
			if (!done(path)) return path;
		}
	}

	function onkeydown(e: KeyboardEvent) {
		const target = e.target as HTMLElement | null;
		if (!active) return;
		if (e.ctrlKey || e.metaKey || e.altKey || target?.closest('input, textarea, select, [contenteditable]')) return;
		const all = shown.map((f) => f.path);
		if (!all.length) return;
		const at = current(all);
		const go = (path: string | undefined) => void (path && jump(path));
		if (e.key === 'v') {
			// Mark the file being read Viewed and go to the next unviewed one; on a viewed file, untick it and stay.
			const path = all[at];
			if (done(path)) mark(path, false);
			else {
				mark(path, true);
				stack.push(path);
				go(unviewed(all, at, 1));
			}
		} else if (e.key === 'V') {
			const path = stack.pop();
			if (path) {
				mark(path, false);
				go(path);
			}
		} else if (e.key === 'n') go(unviewed(all, at, 1));
		else if (e.key === 'N') go(unviewed(all, at, -1));
		else if (e.key === 'w') toggleQuiet();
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
		<!-- While a filter is set, how many of the files show ("1/4"). -->
		<!-- Both titles 36px, so the Diff title's buttons clear its lines and the two stay level. -->
		<div class="contents [&>*]:h-9">
		<PaneTitle title="Files" count={filter.trim() ? `${shown.length}/${files.length}` : files.length}>
			<button type="button" class="ml-auto grid size-5 place-content-center rounded text-muted-foreground hover:bg-muted hover:text-foreground" aria-label="Hide files" title="Hide files" onclick={() => setTreeHidden(true)}>
				<svg class="size-3.5" viewBox="0 0 16 16" fill="none" stroke="currentColor" stroke-width="1.5" aria-hidden="true"><path d="m10 4-4 4 4 4" /></svg>
			</button>
		</PaneTitle>
		</div>
		<div class="flex min-h-0 flex-1 flex-col gap-2 p-2">
			<SearchField label="Find a file" placeholder="Find a file" width="100%" bind:value={filter} />
			{#if shown.length}
				<FileTree {prRef} files={shown} onjump={jump} />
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
				{#if !prRef.local || prRef.index}<ReviewBar />{/if}<DiffLayoutBar />
				<Button pressed={oneFile} title="Show one file at a time, with Previous and Next under it" onclick={() => setOneFile(!oneFile)}>One file</Button>
			</div>
		</PaneTitle>
		</div>
		{#if comments.showOutdated && outdatedThreads().length}
			<div class="flex max-h-[40vh] shrink-0 flex-col gap-2 overflow-y-auto border-b border-border p-3" data-testid="outdated-threads">
				{#each outdatedThreads() as t (t.id)}<ThreadView thread={t} onopen={() => onthread?.({ ...t, outdated: false })} />{/each}
			</div>
		{/if}
		<div class="flex min-h-0 min-w-0 flex-1 flex-col gap-4 overflow-y-auto" bind:this={scroller} data-testid="diff-scroller">
			{#each listed as f (f.path)}
				<section id={anchor(f.path)} class="scroll-mt-3 overflow-clip border border-black/40" aria-label={f.path}>
					<DiffFileHeader {prRef} file={f} />
					{#if !folded(f.path, f.viewed)}
						<ChangesDiff {prRef} file={f} moves={moved} onjump={jump} />
					{/if}
				</section>
			{/each}
			{#if oneFile && shown.length}
				<!-- Under the file: back and forth through the files in order, stopping at either end. -->
				<nav class="flex items-center gap-3 px-3 pb-4" aria-label="Files, one at a time" data-testid="file-steps">
					<button type="button" class="{btn()} min-w-0 max-w-[40%]" disabled={at === 0} onclick={() => step(-1)}>
						<span class="truncate">‹ {shown[at - 1]?.path.split('/').pop() ?? 'Previous'}</span>
					</button>
					<span class="mx-auto font-mono text-[11px] text-muted-foreground">{at + 1} / {shown.length}</span>
					<button type="button" class="{btn()} min-w-0 max-w-[40%]" disabled={at === shown.length - 1} onclick={() => step(1)}>
						<span class="truncate">{shown[at + 1]?.path.split('/').pop() ?? 'Next'} ›</span>
					</button>
				</nav>
			{/if}
		</div>
	</div>
</div>
