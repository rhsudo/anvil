<script lang="ts">
	// The Changes file list as a tree: folders › files › the symbols each file changed (the donor's ChangesSymbolTree,
	// without @pierre/trees). Each row has a chevron when it has rows under it, then its icon: a folder, the file's type
	// (lib/file-icons.ts), or the symbol's kind tinted by its change (lib/tree-icons.ts). A viewed file or symbol reads
	// muted and struck through (files are ticked, in the diff with `v` or the header's Viewed, or a folder here); symbols
	// are for finding one's way and jump to their code.
	import { filesUnder, folderTree, symbolIcon, symbolTint, viewedCount, type Folder, type Tree } from '#lib/changes/tree.svelte.ts';
	import { fileIcon } from '#lib/file-icons.ts';
	import { fileViewed, review, tick } from '#lib/review.svelte.ts';
	import { treeIconMask } from '#lib/tree-icons.ts';
	import { btn } from '@anvil/design-system';
	import type { PrFile } from '../client/anvil/v1/pr_pb.ts';
	import type { Place, PrRef } from '#lib/review.svelte.ts';

	let {
		tree,
		prRef,
		files,
		onjump
	}: { tree: Tree; prRef: PrRef; files: PrFile[]; onjump: (path: string, place?: Place) => void } = $props();

	const root = $derived(folderTree(files));
	const { isClosed, toggle, toggleSymbols } = $derived(tree);

	const row = 'flex items-center gap-1 rounded px-1 py-0.5 hover:bg-accent';
	const done = 'text-muted-foreground line-through';
	const icon = 'inline-flex size-4 shrink-0 items-center justify-center';
</script>

{#snippet chevron(key: string, label: string)}
	<button
		type="button"
		class="{icon} rounded text-muted-foreground hover:text-foreground"
		aria-label="{isClosed(key) ? 'Expand' : 'Collapse'} {label}"
		onclick={() => toggle(key)}
	>
		<span class="{icon} bg-current transition-transform {isClosed(key) ? '' : 'rotate-90'}" style:mask={treeIconMask('chevron')}></span>
	</button>
{/snippet}

{#snippet spacer()}<span class={icon} aria-hidden="true"></span>{/snippet}

{#snippet folder(f: Folder, depth: number)}
	{#if f.path}
		{@const under = filesUnder(f)}
		{@const count = viewedCount(f)}
		<li role="treeitem" aria-expanded={!isClosed(f.path)} aria-selected="false" data-testid="tree-folder" data-path={f.path}>
			<div class="{row} group" style:padding-left="{depth * 0.75 + 0.25}rem">
				{@render chevron(f.path, f.name)}
				<span
					class="{icon} bg-current text-muted-foreground"
					style:mask={treeIconMask(isClosed(f.path) ? 'folder' : 'folder-open')}
					aria-hidden="true"
				></span>
				<button type="button" class="min-w-0 flex-1 truncate text-left" onclick={() => toggle(f.path)}>{f.name}</button>
				<span class="tabular-nums text-muted-foreground">{count}/{under.length}</span>
				<button
					type="button"
					class="rounded px-1 text-muted-foreground opacity-0 group-hover:opacity-100 hover:text-foreground focus-visible:opacity-100"
					title={count < under.length ? 'Mark folder as viewed' : 'Mark folder as unviewed'}
					aria-label="Mark folder {f.name} as {count < under.length ? 'viewed' : 'unviewed'}"
					onclick={() =>
						tick(
							prRef,
							under.map((x) => x.path),
							[],
							count < under.length
						)}>{count < under.length ? '✓' : '↺'}</button
				>
			</div>
			{#if !isClosed(f.path)}
				<ul role="group">{@render children(f, depth + 1)}</ul>
			{/if}
		</li>
	{:else}
		{@render children(f, depth)}
	{/if}
{/snippet}

{#snippet children(f: Folder, depth: number)}
	{#each f.folders as sub (sub.path)}{@render folder(sub, depth)}{/each}
	{#each f.files as file (file.path)}
		{@const viewed = fileViewed(file.path, file.viewed)}
		{@const symbols = review.files[file.path]?.symbols ?? []}
		{@const look = fileIcon(file.path)}
		{@const key = `file:${file.path}`}
		<li
			role="treeitem"
			aria-expanded={symbols.length ? !isClosed(key) : undefined}
			aria-selected="false"
			data-testid="tree-file"
			data-path={file.path}
			data-viewed={viewed}
		>
			<div class={row} style:padding-left="{depth * 0.75 + 0.25}rem">
				{#if symbols.length}{@render chevron(key, file.path)}{:else}{@render spacer()}{/if}
				<span class={icon} aria-hidden="true">
					<img src={look.light} alt="" width="16" height="16" class="block dark:hidden" />
					<img src={look.dark} alt="" width="16" height="16" class="hidden dark:block" />
				</span>
				<button
					type="button"
					class="min-w-0 flex-1 truncate text-left {viewed ? done : ''}"
					title="{file.previousPath ? `${file.previousPath} → ${file.path}` : file.path}{viewed ? ' (viewed)' : ''}"
					onclick={() => onjump(file.path)}>{file.path.split('/').pop()}</button
				>
				{#if review.files[file.path]?.noise?.allHidden}
					<!-- Every change is quiet and hidden: a short word in place of its counts (the donor's TREE_WORDS). -->
					<span class="text-muted-foreground" title={review.files[file.path]?.noise?.label}>{review.files[file.path]?.noise?.word}</span>
				{:else}
					<span class="tabular-nums text-[color:var(--color-success)]">+{file.additions}</span>
					<span class="tabular-nums text-[color:var(--color-danger)]">−{file.deletions}</span>
				{/if}
			</div>
			{#if symbols.length && !isClosed(key)}
				<ul role="group">
					{#each tree.visible(file.path, symbols) as { s, parent } (s.id)}
						<li
							role="treeitem"
							aria-expanded={parent ? !isClosed(`${file.path}#${s.id}`) : undefined}
							aria-selected="false"
							data-testid="tree-symbol"
							data-id={s.id}
						>
							<div class={row} style:padding-left="{(depth + 1 + s.depth) * 0.75 + 0.25}rem">
								{#if parent}{@render chevron(`${file.path}#${s.id}`, s.name)}{:else}{@render spacer()}{/if}
								<span class="{icon} bg-current {symbolTint(s)}" style:mask={treeIconMask(symbolIcon(s))} aria-hidden="true"></span>
								<button
									type="button"
									class="min-w-0 flex-1 truncate text-left font-mono {s.item && !s.quiet && !s.moveAway ? '' : 'text-muted-foreground'}"
									title={[s.spoken, s.quiet && `${s.quiet}: every change is quiet`, s.moved].filter(Boolean).join('. ')}
									onclick={() =>
										s.moveAway && s.movePath
											? onjump(s.movePath, { side: s.moveSide, line: s.moveLine, end: s.moveLine })
											: onjump(file.path, s)}>{s.name}</button
								>
								{#if s.moveAway}<span class="text-muted-foreground" title={s.moved}>Moved</span>
								{:else if s.moveInto}<span class="text-muted-foreground" title={s.moved} aria-label={s.moved}>⇄</span>
								{:else if s.quiet}<span class="text-muted-foreground">Quiet</span>{/if}
							</div>
						</li>
					{/each}
				</ul>
			{/if}
		</li>
	{/each}
{/snippet}

<div class="flex justify-end">
	<button type="button" class="{btn('ghost')} text-[length:var(--type-caption)]" onclick={toggleSymbols} data-testid="toggle-symbols"
		>{tree.symbolsClosed ? 'Expand all symbols' : 'Collapse all symbols'}</button
	>
</div>
<ul role="tree" aria-label="Changed files" class="min-h-0 flex-1 overflow-y-auto text-[length:var(--type-caption)]" data-testid="file-list">
	{@render folder(root, 0)}
</ul>
