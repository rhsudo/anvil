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
	import { markSection } from '#lib/here.ts';
	import { comments, outdatedThreads } from '#lib/comments.svelte.ts';
	import { failedTicks, fileViewed, folded, tick, unfold, type Place, type PrRef } from '#lib/review.svelte.ts';
	import { PaneTitle, SearchField } from '@anvil/design-system';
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
	/** The diffs' own scroll box: what "the top of the screen" means for the file being read. */
	let scroller = $state<HTMLElement>();
	let stack: string[] = [];
	const done = (path: string) => fileViewed(path, files.find((f) => f.path === path)?.viewed);
	const mark = (path: string, viewed: boolean) => tick(prRef, [path], [], viewed);

	/** Goes to a file, or to one of its symbols (a folded file opens first), and marks the place. */
	export async function jump(path: string, row?: Place) {
		cursor = path;
		if (row && folded(path, files.find((f) => f.path === path)?.viewed)) {
			unfold(path);
			await rendered();
		}
		const section = document.getElementById(anchor(path));
		if (!section) return;
		// shortcut: a removed symbol (old side) or one inside a hidden gap scrolls to its file; revealing it comes later.
		if (row && row.side === 'after' && markSection(section, row.line, Math.max(row.line, row.end))) return;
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
</script>

<svelte:window {onkeydown} />

<!-- Two panes, as the design system's PR screen: the tree with its search, and the diffs under a title that holds the
     review and the layout. Below the titles, the tree and the diffs scroll apart. -->
<div class="grid min-h-0 flex-1 grid-cols-[var(--ds-tree-w)_1px_minmax(0,1fr)]">
	<aside class="flex min-h-0 flex-col" aria-label="Files">
		<!-- While a filter is set, how many of the files show ("1/4"). -->
		<PaneTitle title="Files" count={filter.trim() ? `${shown.length}/${files.length}` : files.length} />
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
	<div class="bg-border"></div>
	<div class="flex min-h-0 min-w-0 flex-col">
		<PaneTitle title="Diff">
			<!-- The title's caps stop here: the review form and the menus read as text. -->
			<div class="flex items-center gap-1.5 font-sans text-[length:var(--type-control)] font-normal normal-case tracking-normal text-foreground">
				<span class="mr-1 font-mono text-[11px] text-muted-foreground" data-testid="diff-totals"
					>{files.length} {files.length === 1 ? 'file' : 'files'} · <span class="text-[color:var(--code-added)]">+{additions}</span>
					<span class="text-[color:var(--code-deleted)]">−{deletions}</span></span
				>
				{#if !prRef.local}<ReviewBar />{/if}<DiffLayoutBar />
			</div>
		</PaneTitle>
		{#if comments.showOutdated && outdatedThreads().length}
			<div class="flex max-h-[40vh] shrink-0 flex-col gap-2 overflow-y-auto border-b border-border p-3" data-testid="outdated-threads">
				{#each outdatedThreads() as t (t.id)}<ThreadView thread={t} onopen={() => onthread?.({ ...t, outdated: false })} />{/each}
			</div>
		{/if}
		<div class="flex min-h-0 min-w-0 flex-1 flex-col gap-4 overflow-y-auto p-3" bind:this={scroller} data-testid="diff-scroller">
			{#each shown as f (f.path)}
				<section id={anchor(f.path)} class="scroll-mt-3 overflow-clip rounded-md border border-black/40" aria-label={f.path}>
					<DiffFileHeader {prRef} file={f} />
					{#if !folded(f.path, f.viewed)}
						<ChangesDiff {prRef} file={f} moves={moved} onjump={jump} />
					{/if}
				</section>
			{/each}
		</div>
	</div>
</div>
