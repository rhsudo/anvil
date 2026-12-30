<script lang="ts">
	// One file's diff on the desktop, in a pull request, a local review, a commit and the guide. Its behaviour is
	// changes/file.svelte.ts's.
	import { Skeleton } from '@anvil/design-system';
	import { changesRead, crumbWords, FileDiff, lines, STEP } from '#lib/changes/file.svelte.ts';
	import HunkCode from '#lib/changes/HunkCode.svelte';
	import LockWords from '#lib/changes/LockWords.svelte';
	import TakenBack from '#lib/changes/TakenBack.svelte';
	import { spotsIn } from '#lib/comments.svelte.ts';
	import { appearance } from '#lib/diff.svelte.ts';
	import type { PrFile } from '../client/anvil/v1/pr_pb.ts';
	import type { Place, PrRef } from '#lib/review.svelte.ts';

	let {
		prRef,
		file,
		moves = false,
		commit = '',
		cameBack = false,
		onjump
	}: {
		prRef: PrRef;
		file: PrFile;
		/** The PR's moves are matched: ask for this file's notes. */
		moves?: boolean;
		/** One of the PR's commits: the file in that commit. Its outline stays here, apart from the PR's review state. */
		commit?: string;
		/** The reader had read the file when the page opened: what they read is folded. */
		cameBack?: boolean;
		onjump?: (path: string, place?: Place) => void;
	} = $props();

	const diff = new FileDiff(() => ({ prRef, file, moves, commit, quiet: appearance.quiet, cameBack, spots: () => spotsIn(file.path, true), onjump }));
	const { items, summary, structured, whole, noise, quietHidden, lockHidden, parts, rows, since, status, error, loading, reveal, show, jump, go } = $derived(diff);

	/** The outline's height: the hunk headers stick below it. */
	let outlineHeight = $state(0);
	const bar =
		'flex min-h-[calc(var(--leading-code)*1.5)] items-center gap-3 border-b border-black/40 bg-[#2d333b] pr-3 font-mono text-[length:var(--type-caption)] text-[#a9b4c2]';
	const control =
		'rounded px-1.5 py-0.5 hover:bg-white/10 hover:text-[#c5ccd6] focus-visible:outline-2 focus-visible:outline-[color:var(--code-ring)] disabled:opacity-50';
</script>

<div
	class="bg-[#22272e]"
	style:--outline-h={items.length ? `${outlineHeight}px` : undefined}
	data-testid="changes-diff" data-path={file.path} data-structured={structured || undefined} aria-busy={loading} bind:this={diff.host}>
	{#if error}
		<p class="px-3 py-2 text-[length:var(--type-caption)] text-[color:var(--code-deleted)]" role="alert">{error}</p>
	{:else if file.binary}
		<p class="px-3 py-2 text-[length:var(--type-caption)] text-[#a9b4c2]">Binary file not shown.</p>
	{:else if file.unchangedMove && !whole}
		<div class="{bar} pl-3">
			<span>Renamed from {file.previousPath}; its contents are unchanged.</span>
			<button type="button" class={control} onclick={() => (diff.whole = true)}>Show file</button>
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
		<div class="{bar} py-1 pl-3" data-testid="quiet-lock">
			<span class="flex-none">Lock file</span>
			<LockWords {file} />
			<button type="button" class="{control} flex-none" onclick={() => (diff.lockShown = true)}>Show changes</button>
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
			<button type="button" class={control} onclick={() => diff.showQuiet('file')}>Show changes</button>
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
	{#if since?.why && diff.code}
		<p class="px-3 py-2 text-[length:var(--type-caption)] text-[#a9b4c2]" role="status" data-testid="not-compared">Can’t tell what changed since you read this file, so all of it shows. {since.why}</p>
	{/if}
	{#if since}<TakenBack list={since.takenBack} class="text-[length:var(--type-caption)]" />{/if}
	{#each rows as row (row.key)}
		{#if row.read}
			<div class="{bar} pl-3" data-testid="read-before">
				<span class="tabular-nums">{changesRead(row.read.length)}</span>
				<button type="button" class={control} onclick={() => diff.showRead(row.read)}>Show</button>
			</div>
		{:else if row.part.part.case === 'hunk'}
			{@const hunk = row.part.part.value}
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
								{@const [keyword, rest] = crumbWords(crumb)}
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
							onclick={() => diff.collapse(hunk.scopeKey)}>{hunk.collapseLabel}</button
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
						<button type="button" class={control} onclick={() => diff.showQuiet(hunk.key)}
							>Show {lines(hunk.noiseLines)}</button
						>
					</div>
				{:else}
				<TakenBack list={hunk.takenBack} class="text-[length:var(--type-caption)]" />
				{#each hunk.moveNotes.filter((n) => n.line === 0) as n (n.text)}
					<div class="px-3 py-0.5 text-[length:var(--type-caption)] text-[#a9b4c2]" title={n.title} data-testid="move-note">
						{#if n.otherPath}
							<button type="button" class="text-left hover:text-[#c5ccd6] hover:underline" onclick={() => go(n)}>⇄ {n.text}</button>
						{:else}⇄ {n.text}{/if}
					</div>
				{/each}
				<HunkCode {hunk} {file} {commit} view={appearance} {go} />
				{/if}
			</div>
		{:else if row.part.part.case === 'gap'}
			{@const gap = row.part.part.value}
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
