<script lang="ts">
	// One file's diff: hunks with their range headers, and the gap bars between them. The server works out every part;
	// the reader's clicks on gap bars are view state, sent back with each request.
	import { ConnectError } from '@connectrpc/connect';
	import { pr } from '#lib/api.ts';
	import { appearance, slice } from '#lib/diff.svelte.ts';
	import type { DiffPart, GapReveal, PrFile } from '../client/anvil/v1/pr_pb.ts';

	let { prRef, file }: { prRef: { owner: string; repo: string; index: number }; file: PrFile } = $props();

	const STEP = 20;
	let clicks = $state<Pick<GapReveal, 'gap' | 'direction'>[]>([]);
	let parts = $state<DiffPart[]>([]);
	let status = $state('');
	let error = $state('');
	let loading = $state(true);

	$effect(() => {
		const reveals = clicks.map((c) => ({ ...c }));
		const path = file.path;
		let current = true;
		loading = true;
		pr.getFileParts({ pr: prRef, path, reveals })
			.then((r) => {
				if (!current) return;
				parts = r.parts;
				status = r.gapStatus;
				error = '';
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
	const layout = $derived(file.status === 'added' || file.status === 'deleted' ? 'unified' : appearance.layout);
	const lines = (n: number) => `${n.toLocaleString()} ${n === 1 ? 'line' : 'lines'}`;
	const bar =
		'flex min-h-[calc(var(--leading-code)*1.5)] items-center gap-3 border-b border-black/40 bg-[#2d333b] pr-3 font-mono text-[length:var(--type-caption)] text-[#a9b4c2]';
	const control =
		'rounded px-1.5 py-0.5 hover:bg-white/10 hover:text-[#c5ccd6] focus-visible:outline-2 focus-visible:outline-[color:var(--code-ring)] disabled:opacity-50';
</script>

<div class="bg-[#22272e]" data-testid="changes-diff" data-path={file.path} aria-busy={loading}>
	{#if error}
		<p class="px-3 py-2 text-[length:var(--type-caption)] text-[color:var(--code-deleted)]" role="alert">{error}</p>
	{:else if file.binary}
		<p class="px-3 py-2 text-[length:var(--type-caption)] text-[#a9b4c2]">Binary file not shown.</p>
	{:else if !file.hasPatch}
		<p class="px-3 py-2 text-[length:var(--type-caption)] text-[#a9b4c2]">No changes to show (renamed or mode change only).</p>
	{/if}
	{#if status === 'mismatch'}
		<p class="px-3 py-2 text-[length:var(--type-caption)] text-[#c5ccd6]" role="status">
			Couldn’t match this file to its diff, so its unchanged lines cannot be shown.
		</p>
	{/if}
	{#each parts as part (part.part.case === 'hunk' ? part.part.value.key : `g${part.part.value?.gap}`)}
		{#if part.part.case === 'hunk'}
			{@const hunk = part.part.value}
			<div class="diff-hunk" data-testid="diff-hunk">
				<div class="{bar} sticky top-[calc(var(--type-diff-file)*1.5+1rem)] z-10 pl-3" data-hunk-header>
					<span class="ml-auto tabular-nums">
						<span class="text-[color:var(--code-added)]">+{hunk.added}</span>
						<span class="text-[color:var(--code-deleted)]">−{hunk.deleted}</span>
					</span>
					<span class="tabular-nums" title={hunk.rangeSpoken} aria-label={hunk.rangeSpoken} data-testid="hunk-range"
						>{hunk.rangeLabel}</span
					>
				</div>
				{#each hunk.slices as s (s.key)}
					<div
						class="[content-visibility:auto] [--diffs-font-family:var(--font-mono)] [--diffs-font-size:var(--type-code)] [--diffs-line-height:var(--leading-code)]"
						style:contain-intrinsic-height="{(layout === 'split' ? s.splitRows : s.unifiedRows) * 20 + 16}px"
						{@attach slice({ patch: s.patch, name: file.path, prevName: file.previousPath, layout, wrap: appearance.wrap })}
					></div>
				{/each}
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
