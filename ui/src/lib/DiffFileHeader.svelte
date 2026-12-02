<script lang="ts">
	// The donor's DiffFileHeader: path (old → new on a rename), status and line counts. It pins above the file's hunks.
	import type { PrFile } from '../client/anvil/v1/pr_pb.ts';

	let { file }: { file: PrFile } = $props();

	const statusTone: Record<string, string> = {
		added: 'text-[color:var(--code-added)]',
		deleted: 'text-[color:var(--code-deleted)]',
		renamed: 'text-[color:var(--code-renamed)]',
		modified: 'text-[#a9b4c2]'
	};
</script>

<header
	class="sticky top-0 z-20 flex items-center gap-3 border-b border-black/40 bg-[#2d333b] px-3 py-2 font-mono text-[length:var(--type-diff-file)] text-[#c5ccd6]"
	data-testid="diff-file-header"
>
	<span class="min-w-0 flex-1 truncate" title={file.path}>
		{#if file.previousPath}<span class="text-[#8b949e]">{file.previousPath} →</span>{/if}
		{file.path}
	</span>
	<span class="text-[length:var(--type-caption)] {statusTone[file.status] ?? ''}">{file.status}</span>
	<span class="text-[length:var(--type-caption)] tabular-nums">
		<span class="text-[color:var(--code-added)]">+{file.additions}</span>
		<span class="text-[color:var(--code-deleted)]">−{file.deletions}</span>
	</span>
</header>
