<!-- One file's diff on a phone. Its behaviour is file.svelte.ts's; what it hides and how it wraps are the phone's own. -->
<script lang="ts">
	import { spotsIn } from '#lib/comments.svelte.ts';
	import { phoneAppearance } from '#lib/diff.svelte.ts';
	import type { Place, PrRef } from '#lib/review.svelte.ts';
	import type { PrFile } from '../../client/anvil/v1/pr_pb.ts';
	import { changesRead, crumbWords, FileDiff, lines, STEP } from './file.svelte.ts';
	import HunkCode from './HunkCode.svelte';
	import LockWords from './LockWords.svelte';
	import PhoneLineComments from './PhoneLineComments.svelte';
	import TakenBack from './TakenBack.svelte';

	let { prRef, file, commit, moves, cameBack, onjump }: { prRef: PrRef; file: PrFile; commit: string; moves: boolean; cameBack: boolean; onjump: (path: string, place?: Place) => void } = $props();

	const diff = new FileDiff(() => ({ prRef, file, moves, commit, quiet: phoneAppearance.quiet, cameBack, spots: () => spotsIn(file.path, true), onjump }));
	const { items, summary, structured, whole, noise, quietHidden, lockHidden, parts, rows, since, status, error, loading, code, reveal, show, jump, go } = $derived(diff);

	const bar = 'flex min-h-11 items-center gap-1 border-b border-black/40 bg-[#2d333b] pl-3 pr-1 font-mono text-[12px] leading-[1.4] text-[#a9b4c2]';
	const control =
		'min-h-11 min-w-11 flex-none rounded px-2 text-[#c5ccd6] touch-manipulation active:bg-white/10 focus-visible:outline-2 focus-visible:-outline-offset-2 focus-visible:outline-[color:var(--code-ring)] disabled:opacity-50';
	/** A row wider than the screen scrolls by itself. */
	const strip = 'flex min-w-0 flex-1 items-center overflow-x-auto whitespace-nowrap [scrollbar-width:none] [&::-webkit-scrollbar]:hidden';
	const words = 'px-3 py-3 font-sans text-[14px] text-[#c5ccd6] [overflow-wrap:anywhere]';
</script>

<!-- A move note's link is drawn with the code (diff.svelte.ts), at the desktop's size. -->
<div
	class="bg-[#22272e] [&_[data-testid=move-note]_button]:min-h-11 [&_[data-testid=move-note]_button]:min-w-11"
	data-testid="changes-diff"
	data-path={file.path}
	data-structured={structured || undefined}
	aria-busy={loading}
	bind:this={diff.host}
>
	{#if error}
		<p class="{words} text-[color:var(--code-deleted)]" role="alert">{error}</p>
	{:else if file.binary}
		<p class={words}>Binary file not shown.</p>
	{:else if file.unchangedMove && !whole}
		<p class={words}>Renamed from {file.previousPath}; its contents are unchanged.</p>
		<div class={bar}><button type="button" class={control} onclick={() => (diff.whole = true)}>Show file</button></div>
	{:else if !file.hasPatch && !whole}
		<p class={words}>No changes to show (renamed or mode change only).</p>
	{/if}
	{#if status === 'mismatch'}
		<p class={words} role="status">Couldn’t match this file to its diff, so its unchanged lines cannot be shown.</p>
	{/if}
	{#if lockHidden}
		<div class={bar} data-testid="quiet-lock">
			<div class="min-w-0 flex-1 py-2">Lock file · <LockWords {file} /></div>
			<button type="button" class={control} onclick={() => (diff.lockShown = true)}>Show changes</button>
		</div>
	{:else if loading && !parts.length && code}
		<p class={words} role="status">Loading…</p>
	{/if}
	{#if quietHidden && noise}
		<div class={bar} data-testid="quiet-file">
			<span class="flex-1">{noise.label} · {noise.changes} {noise.changes === 1 ? 'change' : 'changes'}, {lines(noise.lines)}</span>
			<button type="button" class={control} onclick={() => diff.showQuiet('file')}>Show changes</button>
		</div>
	{:else if items.length}
		<div class={bar} data-testid="outline">
			<div class={strip} role="group" aria-label={summary}>
				{#each items as s (s.id)}<button type="button" class={control} aria-label={s.spoken} onclick={() => onjump(file.path, s)}>{s.name}</button>{/each}
			</div>
		</div>
	{:else if code && !structured && !lockHidden}
		<!-- The outline's place, so the code doesn't jump once it is read. -->
		<div class={bar} aria-hidden="true"></div>
	{/if}
	{#if since?.why && code}
		<p class={words} role="status" data-testid="not-compared">Can’t tell what changed since you read this file, so all of it shows. {since.why}</p>
	{/if}
	{#if since}<TakenBack list={since.takenBack} class="text-[12px]" />{/if}
	{#each rows as row (row.key)}
		{#if row.read}
			<div class={bar} data-testid="read-before">
				<span class="flex-1">{changesRead(row.read.length)}</span>
				<button type="button" class={control} onclick={() => diff.showRead(row.read)}>Show</button>
			</div>
		{:else if row.part.part.case === 'hunk'}
			{@const hunk = row.part.part.value}
			<div data-testid="diff-hunk">
				<div class="{bar} sticky top-0 z-10" data-hunk-header>
					<div class={strip} role="group" aria-label={hunk.crumbsSpoken || hunk.crumbs.map((c) => c.crumb).join(', ') || hunk.rangeSpoken} data-testid="hunk-crumbs">
						{#each hunk.crumbs as crumb, i (i)}
							{@const [keyword, rest] = crumbWords(crumb)}
							{#if i > 0}<span aria-hidden="true">›</span>{/if}
							{#if crumb.provisional}
								<code class="px-2">{crumb.crumb}</code>
							{:else}
								<button type="button" class="{control} {i === hunk.crumbs.length - 1 ? 'font-semibold' : ''}" title={crumb.jumpLabel} data-testid="hunk-crumb" onclick={() => jump(crumb)}
									><code>{#if keyword}<span class="text-[#b969f3]">{keyword}</span> {/if}{rest}</code></button
								>
							{/if}
						{/each}
					</div>
					<span class="flex-none pr-2 tabular-nums" title={hunk.rangeSpoken} data-testid="hunk-range">{hunk.rangeLabel}</span>
				</div>
				{#if hunk.scopeKey}
					<div class={bar}><button type="button" class={control} data-testid="collapse-scope" onclick={() => diff.collapse(hunk.scopeKey)}>{hunk.collapseLabel}</button></div>
				{:else if hunk.reveal && hunk.revealLabel}
					{@const r = hunk.reveal}
					<div class={bar}><button type="button" class={control} data-testid="show-definition" onclick={() => show(r)}>{hunk.revealLabel}</button></div>
				{/if}
				{#if hunk.noiseLabel}
					<div class={bar} data-testid="quiet-hunk">
						<span class="flex-1">{hunk.noiseLabel}</span>
						<button type="button" class={control} onclick={() => diff.showQuiet(hunk.key)}>Show {lines(hunk.noiseLines)}</button>
					</div>
				{:else}
					<TakenBack list={hunk.takenBack} class="text-[12px]" />
					{#each hunk.moveNotes.filter((n) => n.line === 0) as n (n.text)}
						<div class="px-3 font-sans text-[12px] text-[#a9b4c2]" data-testid="move-note">
							{#if n.otherPath}<button type="button" class="text-left" onclick={() => go(n)}>⇄ {n.text}</button>{:else}<p class="py-2">⇄ {n.text}</p>{/if}
						</div>
					{/each}
					<HunkCode {hunk} {file} {commit} view={phoneAppearance} {go} under={PhoneLineComments} />
				{/if}
			</div>
		{:else if row.part.part.case === 'gap'}
			{@const gap = row.part.part.value}
			{@const known = gap.hidden !== undefined}
			{@const blocked = status === 'mismatch'}
			<div class={bar} data-testid="gap-bar">
				{#if known && gap.hidden! <= STEP}
					<button type="button" class={control} disabled={blocked} onclick={reveal(gap.gap, 'all')}>Show {lines(gap.hidden!)}</button>
				{:else}
					{#if gap.above}<button type="button" class={control} disabled={blocked} aria-label="Show {STEP} lines below the change above" onclick={reveal(gap.gap, 'down')}>↓ {STEP}</button>{/if}
					{#if gap.below}<button type="button" class={control} disabled={blocked} aria-label="Show {STEP} lines above the change below" onclick={reveal(gap.gap, 'up')}>↑ {STEP}</button>{/if}
					<span class="flex-1 text-center tabular-nums">{known ? `${gap.hidden!.toLocaleString()} hidden` : 'Unchanged lines below'}</span>
					<button type="button" class={control} disabled={blocked} onclick={reveal(gap.gap, 'all')}>{known ? 'Show all' : 'Show the rest'}</button>
				{/if}
			</div>
		{/if}
	{/each}
</div>
