<script lang="ts" module>
	// Structure requests read files from Forgejo on a cold server, and a browser opens at most 6 connections to a host:
	// unlimited, they fill every one, and the highlighter's language chunks queue behind them, so no diff draws.
	const STRUCTURE_AT_ONCE = 2;
	let running = 0;
	const waiting: (() => void)[] = [];
	async function limited<T>(run: () => Promise<T>): Promise<T> {
		while (running >= STRUCTURE_AT_ONCE) await new Promise<void>((resolve) => waiting.push(resolve));
		running++;
		try {
			return await run();
		} finally {
			running--;
			waiting.shift()?.();
		}
	}
</script>

<script lang="ts">
	// One file's diff: hunks with their range headers and breadcrumbs, and the gap bars between them. The server works out
	// every part; the reader's clicks on gap bars, the definitions they show and the scopes they collapse are view state,
	// sent back with each request. The first request is the patch alone (crumbs from hunk headers); the second asks for
	// the file's structure, so crumbs resolve in place.
	import { ConnectError } from '@connectrpc/connect';
	import { tick, untrack } from 'svelte';
	import { Skeleton } from '@anvil/design-system';
	import { pr } from '#lib/api.ts';
	import { isLockFile } from '#lib/lockFiles.ts';
	import { appearance, sharedScroll, slice } from '#lib/diff.svelte.ts';
	import { markJump } from '#lib/here.ts';
	import { answersFor, review, setNoise, setSymbols } from '#lib/review.svelte.ts';
	import { rangesIn, spotsIn } from '#lib/comments.svelte.ts';
	import type { SliceNote } from '#lib/diff.svelte.ts';
	import type { Crumb, DefinitionReveal, DiffPart, FileNoise, GapReveal, MoveNote, PrFile, SymbolRow } from '../client/anvil/v1/pr_pb.ts';
	import type { Place, PrRef } from '#lib/review.svelte.ts';

	let {
		prRef,
		file,
		moves = false,
		commit = '',
		onjump
	}: {
		prRef: PrRef;
		file: PrFile;
		/** The PR's moves are matched: ask for this file's notes. */
		moves?: boolean;
		/** One of the PR's commits: the file in that commit. Its outline stays here, apart from the PR's review state. */
		commit?: string;
		onjump?: (path: string, place?: Place) => void;
	} = $props();
	let own = $state<{ symbols: SymbolRow[]; summary: string }>({ symbols: [], summary: '' });
	// The outline: the file's review items, as the tree lists them.
	const items = $derived((commit ? own.symbols : (review.files[file.path]?.symbols ?? [])).filter((r) => r.item));
	const summary = $derived(commit ? own.summary : review.files[file.path]?.summary);

	const STEP = 20;
	let clicks = $state<Pick<GapReveal, 'gap' | 'direction'>[]>([]);
	let shows = $state<{ reveal: DefinitionReveal; afterReveals: number }[]>([]);
	let collapsed = $state<string[]>([]);
	let structure = $state(false);
	/** The file's structure has arrived (crumbs resolved, outline read): tests wait on it rather than on time. */
	let structured = $state(false);
	/** Quiet hunks the reader opened (their keys), or "file" for an all-quiet file. */
	let shownNoise = $state<string[]>([]);
	/** An unchanged rename the reader asked to see. */
	let whole = $state(false);
	let noise = $state<FileNoise>();
	const quietHidden = $derived(!!noise?.allHidden && !shownNoise.includes('file'));
	/** A lock file is quiet until the reader opens it: not even asked for, so a big one costs nothing. */
	let lockShown = $state(false);
	const lockHidden = $derived(isLockFile(file.path) && !lockShown);
	let parts = $state<DiffPart[]>([]);
	let status = $state('');
	let error = $state('');
	let loading = $state(true);
	let host = $state<HTMLElement>();
	/** A move note's link: the other end, in this file or another. */
	const go = (note: SliceNote) => onjump?.(note.otherPath, { side: note.otherSide, line: note.otherLine, end: note.otherLine });
	const noteJson = (notes: MoveNote[]) =>
		notes.length
			? JSON.stringify(
					notes.map((n) => ({ side: n.side, line: n.line, text: n.text, title: n.title, otherPath: n.otherPath, otherSide: n.otherSide, otherLine: n.otherLine }))
				)
			: undefined;

	/** The outline's height: the hunk headers stick below it. */
	let outlineHeight = $state(0);
	/** A crumb's jump waiting for its definition to be shown. */
	let here: { start: number; end: number } | undefined;

	$effect(() => {
		if (lockHidden) {
			loading = false;
			return;
		}
		const request = {
			pr: prRef,
			path: file.path,
			reveals: clicks.map((c) => ({ ...c })),
			shows: shows.map((s) => ({ ...s })),
			collapsed: [...collapsed],
			structure,
			quiet: { ...appearance.quiet },
			shownNoise: [...shownNoise],
			moves,
			whole,
			commit
		};
		let current = true;
		loading = true;
		// Read without tracking: a tick's answer must not ask for the file again.
		const asked = untrack(() => answersFor(file.path));
		(request.structure ? limited(() => pr.getFileParts(request)) : pr.getFileParts(request))
			.then(async (r) => {
				if (!current) return;
				parts = r.parts;
				status = r.gapStatus;
				error = '';
				if (request.structure && commit) own = { symbols: r.symbols, summary: r.outlineSummary };
				else if (request.structure) {
					setSymbols(file.path, r.symbols, r.outlineSummary, r.viewed, asked);
					noise = r.noise;
					setNoise(file.path, r.noise);
				}
				if (request.structure) structured = true;
				structure = true;
				if (here && host) {
					const { start, end } = here;
					here = undefined;
					// Once the new slices are attached: unchanged ones have their rows, new ones mark as they draw.
					await tick();
					markJump(host, start, end);
				}
			})
			.catch((e) => {
				if (current) error = ConnectError.from(e).rawMessage;
			})
			.finally(() => {
				if (current) loading = false;
			});
		return () => (current = false);
	});

	const reveal = (gap: number, direction: string) => () => (clicks = [...clicks, { gap, direction }]);
	const show = (r: DefinitionReveal) => (shows = [...shows, { reveal: { ...r }, afterReveals: clicks.length }]);
	/** A crumb's jump: show its definition if part of it is hidden, then mark it where it is. */
	function jump(crumb: Crumb) {
		if (crumb.reveal) {
			here = { start: crumb.start, end: crumb.end };
			show(crumb.reveal);
		} else if (host) markJump(host, crumb.start, crumb.end);
	}
	/** The crumb's text, its kind word split off so it can take the keyword tint. */
	const words = (c: Crumb) =>
		c.keyword && c.crumb.startsWith(`${c.keyword} `) ? [c.keyword, c.crumb.slice(c.keyword.length + 1)] : ['', c.crumb];
	const lines = (n: number) => `${n.toLocaleString()} ${n === 1 ? 'line' : 'lines'}`;
	const bar =
		'flex min-h-[calc(var(--leading-code)*1.5)] items-center gap-3 border-b border-black/40 bg-[#2d333b] pr-3 font-mono text-[length:var(--type-caption)] text-[#a9b4c2]';
	const control =
		'rounded px-1.5 py-0.5 hover:bg-white/10 hover:text-[#c5ccd6] focus-visible:outline-2 focus-visible:outline-[color:var(--code-ring)] disabled:opacity-50';
</script>

<div
	class="bg-[#22272e]"
	style:--outline-h={items.length ? `${outlineHeight}px` : undefined}
	data-testid="changes-diff" data-path={file.path} data-structured={structured || undefined} aria-busy={loading} bind:this={host}>
	{#if error}
		<p class="px-3 py-2 text-[length:var(--type-caption)] text-[color:var(--code-deleted)]" role="alert">{error}</p>
	{:else if file.binary}
		<p class="px-3 py-2 text-[length:var(--type-caption)] text-[#a9b4c2]">Binary file not shown.</p>
	{:else if file.unchangedMove && !whole}
		<div class="{bar} pl-3">
			<span>Renamed from {file.previousPath}; its contents are unchanged.</span>
			<button type="button" class={control} onclick={() => (whole = true)}>Show file</button>
		</div>
	{:else if !file.hasPatch && !whole}
		<p class="px-3 py-2 text-[length:var(--type-caption)] text-[#a9b4c2]">No changes to show (renamed or mode change only).</p>
	{/if}
	{#if status === 'mismatch'}
		<p class="px-3 py-2 text-[length:var(--type-caption)] text-[#c5ccd6]" role="status">
			Couldn’t match this file to its diff, so its unchanged lines cannot be shown.
		</p>
	{/if}
	{#if lockHidden}
		<div class="{bar} pl-3" data-testid="quiet-lock">
			<span>Lock file</span>
			<span class="tabular-nums">{lines(file.additions + file.deletions)} changed</span>
			<button type="button" class={control} onclick={() => (lockShown = true)}>Show changes</button>
		</div>
	{:else if (file.hasPatch || whole) && !error && !file.binary && !(file.unchangedMove && !whole) && !structured}
		<!-- The outline's place, kept until the structure pass fills it (two files at a time), so the code doesn't jump. -->
		<div class="{bar} pl-3" aria-hidden="true"><Skeleton class="w-[28%]" /></div>
	{/if}
	{#if loading && !parts.length && (file.hasPatch || whole) && !error && !file.binary}
		<!-- The code's place: a bar per changed line (20px rows, as the code), up to a screenful, until the patch arrives. -->
		<Skeleton lines={Math.min(file.additions + file.deletions + 6, 16)} class="gap-[10px] py-[13px] pr-6 pl-14" />
	{/if}
	{#if quietHidden && noise}
		<!-- Every change is quiet and hidden: the file is one bar (the donor's "Reformatted · 3 changes, 40 lines"). -->
		<div class="{bar} pl-3" data-testid="quiet-file">
			<span>{noise.label}</span>
			<span class="tabular-nums">{noise.changes} {noise.changes === 1 ? 'change' : 'changes'}, {lines(noise.lines)}</span>
			<button type="button" class={control} onclick={() => (shownNoise = [...shownNoise, 'file'])}>Show changes</button>
		</div>
	{:else if items.length}
		<!-- Under the file header, sticky with it; the hunk headers stick below it. Its chips wrap, up to four lines, then
		     it scrolls inside. -->
		<div
			class="{bar} sticky top-[calc(var(--diff-top,0px)+var(--type-diff-file)*1.5+1rem)] z-10 max-h-[calc(var(--leading-code)*6+0.5rem)] flex-wrap gap-y-1 overflow-y-auto py-1 pl-3 [scrollbar-width:thin]"
			data-testid="outline"
			bind:offsetHeight={outlineHeight}
		>
			<span class="shrink-0">{summary}</span>
			{#each items as s (s.id)}
				<button
					type="button"
					class="shrink-0 rounded border border-white/10 px-1.5 hover:text-[#c5ccd6]"
					title={s.spoken}
					onclick={() => onjump?.(file.path, s)}>{s.name}</button
				>
			{/each}
		</div>
	{/if}
	{#each quietHidden ? [] : parts as part (part.part.case === 'hunk' ? part.part.value.key : `g${part.part.value?.gap}`)}
		{#if part.part.case === 'hunk'}
			{@const hunk = part.part.value}
			<div class="diff-hunk" data-testid="diff-hunk">
				<div class="{bar} sticky top-[calc(var(--diff-top,0px)+var(--type-diff-file)*1.5+1rem+var(--outline-h,0px))] z-10 pl-3" data-hunk-header>
					{#if hunk.crumbs.length}
						{@const provisional = hunk.crumbs.some((c) => c.provisional)}
						<span
							class="flex min-w-0 items-baseline overflow-hidden whitespace-nowrap {provisional ? 'text-[#a9b4c2]' : 'text-[#c5ccd6]'}"
							role="group"
							aria-label={hunk.crumbsSpoken || hunk.crumbs.map((c) => c.crumb).join(', ')}
							title={provisional ? 'From the hunk header; the full location appears once the file is parsed.' : hunk.crumbsSpoken}
							data-testid="hunk-crumbs"
							data-provisional={provisional || undefined}
						>
							{#each hunk.crumbs as crumb, i (i)}
								{@const [keyword, rest] = words(crumb)}
								{@const last = i === hunk.crumbs.length - 1}
								{#if i > 0}<span class="px-[1ch] text-[#a9b4c2]" aria-hidden="true">›</span>{/if}
								{#if provisional}
									<code class="truncate">{crumb.crumb}</code>
								{:else}
									<button
										type="button"
										class="truncate rounded-[3px] hover:underline hover:decoration-[#a9b4c2] hover:underline-offset-[3px] focus-visible:outline-2 focus-visible:outline-[color:var(--code-ring)] {last
											? 'font-semibold'
											: 'text-[#a9b4c2]'}"
										title={crumb.jumpLabel}
										data-testid="hunk-crumb"
										onclick={() => jump(crumb)}
										><code
											>{#if keyword}<span class="text-[#b969f3]">{keyword}</span> {/if}{rest}</code
										></button
									>
								{/if}
							{/each}
						</span>
					{/if}
					{#if hunk.scopeKey}
						<button
							type="button"
							class={control}
							title="Shows whole because it is short. Show only the change and its context."
							data-testid="collapse-scope"
							onclick={() => (collapsed = [...collapsed, hunk.scopeKey])}>{hunk.collapseLabel}</button
						>
					{:else if hunk.reveal && hunk.revealLabel}
						{@const r = hunk.reveal}
						<button
							type="button"
							class={control}
							title={r.kind === 'signature' ? 'Too long to show whole; this shows its signature.' : hunk.revealLabel}
							data-testid="show-definition"
							onclick={() => show(r)}>{hunk.revealLabel}</button
						>
					{/if}
					<span class="ml-auto tabular-nums">
						<span class="text-[color:var(--code-added)]">+{hunk.added}</span>
						<span class="text-[color:var(--code-deleted)]">−{hunk.deleted}</span>
					</span>
					<span class="tabular-nums" title={hunk.rangeSpoken} aria-label={hunk.rangeSpoken} data-testid="hunk-range"
						>{hunk.rangeLabel}</span
					>
				</div>
				{#if hunk.noiseLabel}
					<!-- Every change of the hunk is quiet and hidden: a bar, opened for the rest of the visit. -->
					<div class="{bar} pl-3" data-testid="quiet-hunk">
						<span>{hunk.noiseLabel}</span>
						<button type="button" class={control} onclick={() => (shownNoise = [...shownNoise, hunk.key])}
							>Show {lines(hunk.noiseLines)}</button
						>
					</div>
				{:else}
				{#each hunk.moveNotes.filter((n) => n.line === 0) as n (n.text)}
					<div class="px-3 py-0.5 text-[length:var(--type-caption)] text-[#a9b4c2]" title={n.title} data-testid="move-note">
						{#if n.otherPath}
							<button type="button" class="text-left hover:text-[#c5ccd6] hover:underline" onclick={() => go(n)}>⇄ {n.text}</button>
						{:else}⇄ {n.text}{/if}
					</div>
				{/each}
				<div {@attach sharedScroll}>
				{#each hunk.slices as s, i (s.key)}
					<!-- A const is compared by value: a response with the same patch (the structure pass) keeps the rendered slice. -->
					{@const patch = s.patch}
					<!-- Also by value: a comment change elsewhere keeps this slice; only a new set of lines here redraws it. -->
					{@const spots = commit ? undefined : spotsIn(file.path)}
					{@const ranged = commit ? undefined : rangesIn(file.path)}
					<!-- Strings, so the structure pass (a new hunk object, the same lines) keeps the drawn slice instead of redrawing it. -->
					{@const quiet = hunk.quietLines.join(' ')}
					{@const moved = hunk.movedLines.join(' ')}
					{@const notes = noteJson(hunk.moveNotes.filter((n) => n.line > 0))}
					<div
						class="[content-visibility:auto] data-pending:h-[var(--slice-h)] data-pending:animate-pulse data-pending:bg-[repeating-linear-gradient(to_bottom,transparent_0_5px,rgb(255_255_255/0.06)_5px_15px,transparent_15px_20px)] data-pending:bg-[length:70%_100%] data-pending:bg-[position:56px_8px] data-pending:bg-no-repeat [--diffs-font-family:var(--font-code)] [--diffs-font-size:var(--type-code)] [--diffs-line-height:var(--leading-code)]"
						style:--slice-top={i > 0 ? '0px' : undefined}
						style:--slice-bottom={i < hunk.slices.length - 1 ? '0px' : undefined}
						style:--slice-scrollbar={i < hunk.slices.length - 1 ? 'none' : undefined}
						style:--slice-h="{(appearance.layout === 'split' ? s.splitRows : s.unifiedRows) * 20 + 16}px"
						style:contain-intrinsic-height="var(--slice-h)"
						{@attach slice({
							patch,
							name: file.path,
							prevName: file.previousPath,
							layout: appearance.layout,
							wrap: appearance.wrap,
							quiet,
							moved,
							notes,
							go,
							comments: !commit,
							spots,
							ranged
						})}
					></div>
				{/each}
				</div>
				{/if}
			</div>
		{:else if part.part.case === 'gap'}
			{@const gap = part.part.value}
			{@const known = gap.hidden !== undefined}
			{@const blocked = status === 'mismatch'}
			<div class="{bar} pl-3" data-testid="gap-bar">
				{#if known && gap.hidden! <= STEP}
					<button type="button" class={control} disabled={blocked} onclick={reveal(gap.gap, 'all')}
						>Show {lines(gap.hidden!)}</button
					>
				{:else}
					{#if gap.above}
						<button
							type="button"
							class={control}
							disabled={blocked}
							aria-label="Show {STEP} lines below the change above"
							title="Show {STEP} lines below the change above"
							onclick={reveal(gap.gap, 'down')}>↓</button
						>
					{/if}
					{#if gap.below}
						<button
							type="button"
							class={control}
							disabled={blocked}
							aria-label="Show {STEP} lines above the change below"
							title="Show {STEP} lines above the change below"
							onclick={reveal(gap.gap, 'up')}>↑</button
						>
					{/if}
					<span class="tabular-nums">{known ? `${gap.hidden!.toLocaleString()} hidden` : 'Unchanged lines below'}</span>
					<button
						type="button"
						class={control}
						disabled={blocked}
						title={known ? `Show all ${lines(gap.hidden!)}` : 'Show the rest of the file'}
						onclick={reveal(gap.gap, 'all')}>{known ? 'Show all' : 'Show the rest'}</button
					>
				{/if}
			</div>
		{/if}
	{/each}
</div>
