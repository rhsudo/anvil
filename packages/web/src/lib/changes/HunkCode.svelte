<!-- One hunk's code, for both layouts: its slices, each drawn in its turn, scrolling sideways as one block. -->
<script lang="ts">
	import { rangesIn, spotsIn, type Spot } from '#lib/comments.svelte.ts';
	import type { Appearance } from '#lib/appearance.ts';
	import { marksIn, sharedScroll, slice, sliceLines, type SliceNote } from '#lib/diff.svelte.ts';
	import type { Component } from 'svelte';
	import type { DiffHunk, MoveNote, PrFile } from '../../client/anvil/v1/pr_pb.ts';

	let {
		hunk,
		file,
		commit = '',
		view,
		go,
		under
	}: {
		hunk: DiffHunk;
		file: PrFile;
		/** A commit's diff takes no comments and shows none. */
		commit?: string;
		view: Appearance;
		/** A move note's link. */
		go: (note: SliceNote) => void;
		/** What shows a line's comments, in place of the desktop's threads. A tap on a line then opens the composer, in a sheet. */
		under?: Component<{ spot: Spot }>;
	} = $props();

	const noteJson = (notes: MoveNote[]) =>
		notes.length
			? JSON.stringify(
					notes.map((n) => ({ side: n.side, line: n.line, text: n.text, title: n.title, otherPath: n.otherPath, otherSide: n.otherSide, otherLine: n.otherLine }))
				)
			: undefined;
</script>

<!-- Wrapped lines have nothing to scroll sideways, and lining slices up lays the page out. -->
<div {@attach !view.wrap && sharedScroll}>
	{#each hunk.slices as s, i (s.key)}
		<!-- A const is compared by value: a response with the same patch (the structure pass) keeps the rendered slice. -->
		{@const patch = s.patch}
		{@const rows = sliceLines(patch)}
		<!-- Also by value, and only this slice's own lines: a comment on another line of the file must not redraw it. -->
		{@const spots = commit ? '' : spotsIn(file.path, !under).split(' ').filter((k) => k && rows.includes(k)).join(' ')}
		{@const ranged = commit ? '' : rangesIn(file.path).split(' ').filter((k) => k && rows.includes(`${k[0] === 'b' ? 'before' : 'after'}:${k.slice(1)}`)).join(' ')}
		<!-- Strings, so the structure pass (a new hunk object, the same lines) keeps the drawn slice instead of redrawing it. -->
		{@const quiet = hunk.quietLines.join(' ')}
		{@const moved = hunk.movedLines.join(' ')}
		{@const marks = marksIn(hunk.tokenMarks, rows)}
		{@const notes = noteJson(hunk.moveNotes.filter((n) => n.line > 0))}
		<!-- Not on the phone, which draws one file: Safari's engine at times holds the page for over a second as such slices are first laid out. -->
		<div
			class="{under ? '' : '[content-visibility:auto]'} data-pending:h-[var(--slice-h)] data-pending:animate-pulse data-pending:bg-[repeating-linear-gradient(to_bottom,transparent_0_5px,rgb(255_255_255/0.06)_5px_15px,transparent_15px_20px)] data-pending:bg-[length:70%_100%] data-pending:bg-[position:56px_8px] data-pending:bg-no-repeat [--diffs-font-family:var(--font-code)] [--diffs-font-size:var(--type-code)] [--diffs-line-height:var(--leading-code)]"
			style:--slice-top={i > 0 ? '0px' : undefined}
			style:--slice-bottom={i < hunk.slices.length - 1 ? '0px' : undefined}
			style:--slice-scrollbar={i < hunk.slices.length - 1 ? 'none' : undefined}
			style:--slice-h="{(view.layout === 'split' ? s.splitRows : s.unifiedRows) * 20 + 16}px"
			style:contain-intrinsic-height="var(--slice-h)"
			{@attach slice({
				patch,
				name: file.path,
				prevName: file.previousPath,
				layout: view.layout,
				wrap: view.wrap,
				quiet,
				moved,
				marks,
				notes,
				go,
				comments: commit ? undefined : under ? 'tap' : 'gutter',
				under,
				spots,
				ranged
			})}
		></div>
	{/each}
</div>
