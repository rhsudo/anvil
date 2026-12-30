<!--
	Changes on a phone, a pull request's or one commit's (`head` says which): the list of files (search, folders, each file's symbols, what is viewed), or the open file
	(PhoneFile.svelte), and the sheet that finishes the review. Its behaviour is state.svelte.ts's.
-->
<script lang="ts">
	import { untrack, type Snippet } from 'svelte';
	import { Icon, PhoneSheet, PhoneTextField, phone, press } from '@anvil/design-system';
	import { commentable, comments, open as compose, outdatedThreads, strayDrafts, unfinishedOn } from '#lib/comments.svelte.ts';
	import { fileIcon } from '#lib/file-icons.ts';
	import PhoneDraft from '#lib/PhoneDraft.svelte';
	import PostedToInbox from '#lib/PostedToInbox.svelte';
	import PhoneThread from '#lib/PhoneThread.svelte';
	import { treeIconMask } from '#lib/tree-icons.ts';
	import { placeOf } from '#lib/typed.ts';
	import type { PrFile, SymbolRow } from '../../client/anvil/v1/pr_pb.ts';
	import PhoneFile from './PhoneFile.svelte';
	import PhoneHidden from './PhoneHidden.svelte';
	import type { Changes } from './state.svelte.ts';
	import { filesUnder, folderTree, symbolIcon, symbolTint, type Folder } from './tree.svelte.ts';

	let { changes, head, reread }: { changes: Changes; head?: Snippet; /** After a refused review: the pull request as it is now. */ reread?: () => unknown } = $props();

	const { files, shown, tree, finish, after, open, first, viewedCount: done } = $derived(changes);
	let hiding = $state(false);
	const outdated = $derived(changes.commit ? [] : outdatedThreads());
	const stray = $derived(changes.commit ? [] : strayDrafts());
	const s = (n: number, one: string) => `${n} ${one}${n === 1 ? '' : 's'}`;
	const keepPlace = (el: HTMLElement) => untrack(() => void (el.scrollTop = changes.place));

	/** A row's room for the folders it is in; deep ones stop moving right. */
	const indent = (depth: number) => `${16 + Math.min(depth, 6) * 14}px`;
	const line = 'flex min-h-[52px] items-stretch border-b border-border';
	const tap = 'flex min-h-11 min-w-0 flex-1 items-center gap-2.5 py-2 pr-2 text-left touch-manipulation active:bg-muted focus-visible:outline-2 focus-visible:-outline-offset-2 focus-visible:outline-ring';
	const icon = 'inline-flex size-4 flex-none items-center justify-center';
	const alert = 'text-[14px] text-[var(--ds-danger)] [overflow-wrap:anywhere]';
	const quiet = 'text-[13px] text-muted-foreground';
</script>

{#snippet chevron(shut: boolean)}<Icon name="chevron-down" size={18} class="flex-none text-muted-foreground transition-transform {shut ? '-rotate-90' : ''}" />{/snippet}

{#snippet symbol(file: PrFile, row: SymbolRow, depth: number)}
	<li class="border-b border-border" data-testid="tree-symbol">
		<button
			type="button"
			class="{tap} w-full"
			style:padding-left={indent(depth + 1 + row.depth)}
			onclick={() => (row.moveAway && row.movePath ? changes.jump(row.movePath, { side: row.moveSide, line: row.moveLine, end: row.moveLine }) : changes.jump(file.path, row))}
		>
			<span class="{icon} bg-current {symbolTint(row)}" style:mask={treeIconMask(symbolIcon(row))} aria-hidden="true"></span>
			<span class="min-w-0 flex-1 truncate font-mono text-[13px] {row.item && !row.quiet && !row.moveAway ? '' : 'text-muted-foreground'}">{row.name}</span>
			{#if row.moveAway || row.moveInto}<span class={quiet}>Moved</span>{:else if row.quiet}<span class={quiet}>Quiet</span>{/if}
			<span class="sr-only">{[row.spoken, row.moved].filter(Boolean).join('. ')}</span>
		</button>
	</li>
{/snippet}

{#snippet children(f: Folder, depth: number)}
	{#each f.folders as sub (sub.path)}
		{@const under = filesUnder(sub)}
		{@const count = under.filter((x) => changes.viewed(x.path)).length}
		{@const all = count === under.length}
		<li data-testid="tree-folder" data-path={sub.path}>
			<div class={line}>
				<button type="button" class={tap} style:padding-left={indent(depth)} aria-expanded={!tree.isClosed(sub.path)} onclick={() => tree.toggle(sub.path)}>
					{@render chevron(tree.isClosed(sub.path))}
					<span class="min-w-0 flex-1 font-[550] [overflow-wrap:anywhere]">{sub.name}</span>
					<span class="{quiet} tabular-nums">{count}/{under.length}</span>
				</button>
				<button type="button" class="{phone.iconBtn} self-center {all ? '' : 'text-muted-foreground'}" aria-label="Mark folder {sub.name} as {all ? 'unviewed' : 'viewed'}" onclick={() => changes.mark(under.map((x) => x.path), !all)}>
					<Icon name={all ? 'refresh' : 'check'} size={18} />
				</button>
			</div>
			{#if !tree.isClosed(sub.path)}<ul>{@render children(sub, depth + 1)}</ul>{/if}
		</li>
	{/each}
	{#each f.files as file (file.path)}
		{@const viewed = changes.viewed(file.path)}
		{@const noise = changes.noise(file.path)}
		{@const look = fileIcon(file.path)}
		{@const name = file.path.slice(file.path.lastIndexOf('/') + 1)}
		{@const shut = tree.isClosed(`file:${file.path}`)}
		<li data-testid="tree-file" data-path={file.path} data-viewed={viewed}>
			<div class={line}>
				<button type="button" class={tap} style:padding-left={indent(depth)} onclick={() => changes.jump(file.path)}>
					<span class={icon} aria-hidden="true">
						<img src={look.light} alt="" width="16" height="16" class="block dark:hidden" />
						<img src={look.dark} alt="" width="16" height="16" class="hidden dark:block" />
					</span>
					<span class="min-w-0 flex-1">
						<span class="block leading-[1.35] [overflow-wrap:anywhere] {viewed ? 'text-muted-foreground' : 'font-[550]'}">{name}</span>
						<span class="block {quiet} tabular-nums">
							{#if noise?.allHidden}{noise.word}{:else}<span class="text-[color:var(--color-success)]">+{file.additions}</span> <span class="text-[color:var(--color-danger)]">−{file.deletions}</span>{/if}
							{viewed ? ' · Viewed' : ''}
						</span>
					</span>
					{#if viewed}<Icon name="check" size={18} class="flex-none text-[var(--ds-success)]" />{/if}
				</button>
				<button type="button" class="{phone.iconBtn} self-center" aria-label="Symbols in {name}" aria-expanded={!shut} onclick={() => changes.toggleSymbols(file.path)}>{@render chevron(shut)}</button>
			</div>
			{#if !shut}
				{@const rows = tree.visible(file.path, changes.symbols(file.path))}
				{@const read = changes.outline(file.path)}
				<ul>
					{#each rows as { s: row } (row.id)}{@render symbol(file, row, depth)}{:else}
						<li class="border-b border-border py-3 pr-4 {read?.error ? alert : quiet}" style:padding-left={indent(depth + 1)} role={read?.error ? 'alert' : 'status'}>{read?.error ?? (read?.read ? 'No symbols to show.' : 'Loading…')}</li>
					{/each}
				</ul>
			{/if}
		</li>
	{/each}
{/snippet}

{#if open}
	<PhoneFile {changes} file={open} />
{:else}
	<div class="min-h-0 flex-1 overflow-y-auto pb-4 font-sans text-[15px] leading-[1.5]" data-testid="files" {@attach keepPlace} onscroll={(event) => (changes.place = event.currentTarget.scrollTop)}>
		{@render head?.()}
		<div class="flex flex-col gap-2 border-b border-border p-4">
			<label class={phone.search}>
				<Icon name="search" size={18} />
				<input class={phone.searchInput} type="search" placeholder="Find a file" aria-label="Find a file" autocomplete="off" autocapitalize="off" spellcheck="false" bind:value={changes.filter} />
			</label>
			<p class={quiet} data-testid="viewed-count">{done} of {s(files.length, 'file')} viewed{finish.drafts && !changes.commit ? ` · ${s(finish.drafts, 'unsent comment')}` : ''}</p>
			{#if !changes.commit}<button type="button" class={phone.btn('default', true)} aria-haspopup="dialog" onclick={() => (hiding = true)}>Hidden changes</button>{/if}
			{#if changes.since}
				<div class="flex items-center gap-2" data-testid="since-read">
					<p class="{quiet} min-w-0 flex-1" role="status">{changes.since.text}</p>
					{#if changes.only || changes.since.paths.length}<button type="button" class="{phone.btn()} flex-none aria-pressed:bg-muted" aria-pressed={!!changes.only} onclick={changes.toggleOnly}>Show only these</button>{/if}
				</div>
			{/if}
			{#if finish.notice}<p role="status">{finish.notice}</p>{/if}
			{#each changes.failed as t, i (i)}<p role="alert" class={alert}>Viewed not saved: {t.error}</p>{/each}
		</div>
		{#if !changes.commit}
			{#each comments.unfinished as c (placeOf(c))}
				<button type="button" class={phone.row(true)} data-testid="unfinished" onclick={() => compose(c)}>
					<span class={phone.rowText}><span class={phone.rowTitle}>Not finished: {unfinishedOn(c)}</span><span class={phone.rowSub}>{c.body}</span></span>
				</button>
			{/each}
		{/if}
		<ul aria-label="Changed files" data-testid="file-list">{@render children(folderTree(shown), 0)}</ul>
		{#if !shown.length}<p class="p-4 text-muted-foreground">{files.length ? 'No files match.' : 'No files changed.'}</p>{/if}
		{#if comments.posted && !commentable(comments.posted)}<div class="px-4 py-3"><PostedToInbox link="inline-flex min-h-11 items-center" /></div>{/if}
		{#if outdated.length || stray.length}
			<button type="button" class={phone.row(true)} aria-expanded={comments.showOutdated} onclick={() => (comments.showOutdated = !comments.showOutdated)}>
				<span class="{phone.rowText} {phone.rowTitle}">Comments not on this diff ({outdated.length + stray.length})</span>{@render chevron(!comments.showOutdated)}
			</button>
			{#if comments.showOutdated}
				<ul data-testid="outdated-threads">{#each outdated as t (t.id)}<li class="flex flex-col gap-2 border-b border-border px-4 py-3"><PhoneThread thread={t} away /></li>{/each}{#each stray as d (d.id)}<li class="flex flex-col gap-2 border-b border-border px-4 py-3"><PhoneDraft draft={d} away /></li>{/each}</ul>
			{/if}
		{/if}
	</div>
	{#if first || after}
		<div class="{phone.foot} {phone.btns}">
			{#if after}<button type="button" class={phone.btn(first ? 'default' : 'primary')} onclick={after.go}>{after.label[0].toUpperCase() + after.label.slice(1)}</button>{/if}
			{#if first}<button type="button" class={phone.btn('primary')} onclick={() => changes.jump(first)}>{done ? 'Continue reading' : 'Start reading'}</button>{/if}
		</div>
	{/if}
{/if}

<PhoneSheet title="Hidden changes" flush bind:open={hiding}>
	{#if hiding}<PhoneHidden of={{ prRef: changes.prRef, files, cameBack: changes.came, jump: changes.jump }} done={() => (hiding = false)} />{/if}
</PhoneSheet>

<PhoneSheet title="Finish review" flush bind:open={finish.open}>
	<p class="px-4 pb-3 text-muted-foreground">{done} of {s(files.length, 'file')} viewed. {finish.sends}{finish.intoText ? ` ${finish.intoText === 1 ? 'One goes' : `${finish.intoText} go`} into the review’s text: written on an earlier commit, or not on a line of the diff.` : ''}</p>
	<PhoneTextField label="Review summary" multiline placeholder="Leave a comment" bind:value={finish.body} disabled={comments.sending} />
	<div role="radiogroup" aria-label="Review action">
		{#each finish.verdicts as v (v.id)}
			<button type="button" role="radio" aria-checked={finish.event === v.id} class="{phone.row()} disabled:opacity-45" disabled={v.blocked} onclick={() => (finish.event = v.id)}>
				<span class={phone.rowText}><span class={phone.rowTitle}>{v.label}</span><span class={phone.rowSub}>{v.hint}</span></span>
				{#if finish.event === v.id}<Icon name="check" size={20} class="self-center" />{/if}
			</button>
		{/each}
	</div>
	<div class="px-4 pt-3">
		{#if comments.error}<p role="alert" class="{alert} pb-2">{comments.error}</p>{#if reread}<button type="button" class="{phone.btn()} mb-2 w-full" disabled={comments.busy} onclick={reread}>Load the pull request again</button>{/if}{/if}
		<button type="button" class="{phone.btn('primary')} w-full" disabled={!finish.ready} onclick={press(changes.submit)}>Submit review</button>
	</div>
</PhoneSheet>
