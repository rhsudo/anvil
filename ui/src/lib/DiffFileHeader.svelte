<script lang="ts">
	// The donor's DiffFileHeader: path (old → new on a rename), status and line counts. It pins above the file's hunks.
	// With its Viewed tick.
	import { fileViewed, review, tick } from '#lib/review.svelte.ts';
	import type { PrFile } from '../client/anvil/v1/pr_pb.ts';
	import type { PrRef } from '#lib/review.svelte.ts';

	let {
		prRef,
		file,
		commit
	}: {
		prRef: PrRef;
		file: PrFile;
		/** A commit's file: its own Viewed (commit marks), no Quiet. */
		commit?: { viewed: boolean; toggle: () => void };
	} = $props();
	const viewed = $derived(commit ? commit.viewed : fileViewed(file.path, file.viewed));
	// With quiet changes hidden: the code's own counts, and what is hidden (the donor's quietHeader).
	const noise = $derived(commit ? undefined : review.files[file.path]?.noise);
	const quiet = $derived(!!noise?.stat);

	const statusTone: Record<string, string> = {
		added: 'text-[color:var(--code-added)]',
		deleted: 'text-[color:var(--code-deleted)]',
		renamed: 'text-[color:var(--code-renamed)]',
		modified: 'text-[#a9b4c2]'
	};
</script>

<header
	class="sticky top-[var(--diff-top,0px)] z-20 flex items-center gap-3 border-b border-black/40 bg-[#2d333b] px-3 py-2 font-mono text-[length:var(--type-diff-file)] text-[#c5ccd6]"
	data-testid="diff-file-header"
>
	<span class="min-w-0 flex-1 truncate" title={file.path}>
		{#if file.previousPath}<span class="text-[#8b949e]">{file.previousPath} →</span>{/if}
		{file.path}
	</span>
	<span class="text-[length:var(--type-caption)] {statusTone[file.status] ?? ''}">{file.status}</span>
	{#if file.unchangedMove}
		<span class="text-[length:var(--type-caption)] text-[#a9b4c2]" data-testid="unchanged-move">Moved · contents unchanged</span>
	{:else if noise?.allHidden}
		<span class="text-[length:var(--type-caption)] text-[#a9b4c2]" data-testid="quiet-label">{noise.label}</span>
	{:else}
		<span class="text-[length:var(--type-caption)] tabular-nums" title={quiet ? `${file.additions} additions, ${file.deletions} deletions in all` : undefined}>
			<span class="text-[color:var(--code-added)]">+{quiet ? noise!.codeAdded : file.additions}</span>
			<span class="text-[color:var(--code-deleted)]">−{quiet ? noise!.codeDeleted : file.deletions}</span>
		</span>
		{#if quiet}<span class="text-[length:var(--type-caption)] tabular-nums text-[#8b949e]" data-testid="quiet-stat">{noise!.stat}</span>{/if}
	{/if}
	<!-- The donor's .changes-file-actions Viewed: a box drawn for the dark header, a 3:1 outline unchecked, the ring's
	     blue with a dark check when checked. -->
	<label
		class="-my-1 flex cursor-pointer items-center gap-1.5 rounded-md px-1.5 py-1 font-sans text-[length:var(--type-caption)] leading-none whitespace-nowrap hover:bg-white/10"
	>
		<input
			type="checkbox"
			class="m-0 grid size-[15px] flex-none cursor-pointer appearance-none place-content-center rounded-[4px] border-[1.5px] border-[color-mix(in_oklab,#c5ccd6_55%,#2d333b)] bg-transparent before:size-[9px] before:scale-0 before:bg-[#2d333b] before:[clip-path:polygon(14%_44%,0_65%,50%_100%,100%_16%,80%_0%,43%_62%)] before:content-[''] checked:border-[color:var(--code-ring)] checked:bg-[color:var(--code-ring)] checked:before:scale-100 focus-visible:outline-2 focus-visible:outline-offset-2 focus-visible:outline-[color:var(--code-ring)]"
			checked={viewed}
			aria-label="Viewed {file.path}"
			data-testid="file-viewed"
			onchange={() => (commit ? commit.toggle() : tick(prRef, [file.path], [], !viewed))}
		/>
		Viewed
	</label>
</header>
