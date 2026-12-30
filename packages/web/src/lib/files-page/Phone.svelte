<!--
	Files on a phone: a folder's list with the search over it, an open file to read, its text to edit, and the choice when it
	changed on the Mac meanwhile. Each has the whole screen. The behaviour is state.svelte.ts's.
-->
<script lang="ts">
	import { resolve } from '$app/paths';
	import { EmptyState, Icon, PhoneRow, PhoneSheet, phone, press } from '@anvil/design-system';
	import { phoneAppearance, savePhoneAppearance, versions, wholeFile } from '#lib/diff.svelte.ts';
	import TopBar from '#lib/shell/TopBar.svelte';
	import Title from '#lib/Title.svelte';
	import { FileGitState } from '../../client/anvil/v1/files_pb.ts';
	import EditBox from './EditBox.svelte';
	import Formatted from './Formatted.svelte';
	import type { FilesPage } from './state.svelte.ts';
	import { at, leadsTo, nameOf, parent, STATES, whatIs } from './words.ts';

	let { page }: { page: FilesPage } = $props();

	let choosing = $state(false);
	/** Which version shows, when there are two. */
	let version = $state<'both' | 'mac' | 'yours'>('both');

	const where = $derived(page.place ? `${page.place.repo} · ${page.place.branch}` : page.root);
	const text = 'px-4 py-3 font-sans text-[14px] leading-[1.5] text-muted-foreground [overflow-wrap:anywhere]';
	const failed = 'px-4 py-2 font-sans text-[14px] text-[var(--ds-danger)] [overflow-wrap:anywhere]';
	const code = 'min-h-0 flex-1 overflow-y-auto bg-[#0a0a0a]';
	const word = `${phone.iconBtn} px-2 font-sans text-[14px] font-[550]`;

	function wrap() {
		phoneAppearance.wrap = !phoneAppearance.wrap;
		savePhoneAppearance();
	}
</script>

{#snippet wrapButton()}
	<button type="button" class="{word} aria-pressed:bg-muted" aria-label="Wrap long lines" aria-pressed={phoneAppearance.wrap} onclick={wrap}>Wrap</button>
{/snippet}
{#snippet next()}<Icon name="chevron-right" size={22} class="text-muted-foreground" />{/snippet}

{#if page.conflict}
	{@const now = page.conflict.now}
	<Title page={nameOf(page.file)} />
	<TopBar sub={now ? 'Changed on the Mac' : 'Deleted on the Mac'} back={at(page.root, { folder: page.up })}>{@render wrapButton()}</TopBar>
	<div class="flex h-full min-h-0 flex-col" role="region" aria-label="Two versions">
		<p class={text} role="status">
			{#if !now}This file was deleted on the Mac after you opened it. Nothing is saved yet.
			{:else if page.keepable}This file changed on the Mac after you opened it. Nothing is saved yet.
			{:else}This file changed on the Mac, and yours can’t go over it: it is now {whatIs(page.file, now).toLowerCase()}.{/if}
		</p>
		{#if now && page.keepable}
			<div class="grid flex-none grid-cols-3 border-y border-border" role="group" aria-label="Version">
				{#each [['both', 'Compared'], ['mac', 'On the Mac'], ['yours', 'Yours']] as const as [id, label] (id)}
					<button type="button" class="{phone.section} aria-pressed:border-foreground aria-pressed:font-semibold aria-pressed:text-foreground" aria-pressed={version === id} onclick={() => (version = id)}>{label}</button>
				{/each}
			</div>
			{#if version === 'both'}
				<p class="flex-none px-4 py-1.5 font-mono text-[12px]"><span class="text-[color:var(--color-danger)]">− On the Mac</span> <span class="ml-3 text-[color:var(--color-success)]">+ Yours</span></p>
				<div class={code} data-testid="versions" {@attach versions({ name: page.file, old: now.text, text: page.draft, wrap: phoneAppearance.wrap })}></div>
			{:else}
				<div class={code} data-testid="versions" {@attach wholeFile({ name: page.file, text: version === 'mac' ? now.text : page.draft, wrap: phoneAppearance.wrap })}></div>
			{/if}
		{:else}
			<div class={code} data-testid="versions" {@attach wholeFile({ name: page.file, text: page.draft, wrap: phoneAppearance.wrap })}></div>
		{/if}
		<div class="{phone.foot} grid gap-2.5">
			{#if page.error}<p role="alert" class="font-sans text-[14px] text-[var(--ds-danger)]">{page.error}</p>{/if}
			<button type="button" class={phone.btn('primary')} onclick={page.goOn}>Go on editing</button>
			<div class={phone.btns}>
				{#if page.keepable}<button type="button" class={phone.btn()} disabled={page.saving} onclick={press(page.keepMine)}>Keep mine</button>{/if}
				<button type="button" class={phone.btn()} disabled={page.saving} onclick={page.takeTheirs}>{now ? 'Take the Mac’s' : 'Leave it deleted'}</button>
			</div>
		</div>
	</div>
{:else if page.file}
	<Title page={nameOf(page.file)} />
	<TopBar sub={page.dirty ? 'Not saved' : page.editing ? 'Editing' : parent(page.file) || where} back={at(page.root, { folder: page.up })}>
		{#if page.editing}
			<button type="button" class={word} onclick={page.cancel}>Cancel</button>
			<button type="button" class={word} disabled={page.saving || !page.dirty} onclick={press(page.save)}>{page.saving ? 'Saving…' : 'Save'}</button>
		{:else if page.editable}
			{#if page.markdown}<button type="button" class="{word} aria-pressed:bg-muted" aria-label="Raw text" aria-pressed={page.raw} onclick={page.toggleRaw}>Raw</button>{/if}
			{#if !page.markdown || page.raw}{@render wrapButton()}{/if}
			<button type="button" class={word} onclick={page.edit}>Edit</button>
		{/if}
	</TopBar>
	<div class="flex h-full min-h-0 flex-col">
		{#if page.error}
			<div class="flex flex-none items-center">
				<p role="alert" class="{failed} min-w-0 flex-1">{page.error}</p>
				{#if !page.editing}<button type="button" class="{phone.btn('default', true)} mr-4" onclick={page.again}>Try again</button>{/if}
			</div>
		{/if}
		{#if page.unkept}<p role="alert" class={failed}>This browser has no room to keep the edit. Save it before you leave.</p>{/if}
		{#if page.saved}<p role="status" class="flex-none px-4 py-2 font-sans text-[14px] text-[var(--ds-success)]">Saved on your Mac, not committed</p>{/if}
		{#if page.editing}
			<div class="min-h-0 flex-1"><EditBox {page} wrap={phoneAppearance.wrap} size="text-[16px]" /></div>
		{:else if page.markdown && !page.raw}
			<Formatted {page} />
		{:else if page.contents && page.editable}
			<div class={code} data-testid="file" {@attach wholeFile({ name: page.file, text: page.contents.text, wrap: phoneAppearance.wrap, line: page.line })}></div>
		{:else if page.contents}
			<EmptyState title={whatIs(page.file, page.contents)} text="Open it on your Mac." />
		{:else if !page.error}
			<p class={text} role="status">Reading…</p>
		{/if}
	</div>
{:else}
	<Title page={page.folder ? nameOf(page.folder) : 'Files'} />
	<TopBar sub={where} back={page.folder ? at(page.root, { folder: parent(page.folder) }) : undefined}>
		<button type="button" class={phone.iconBtn} aria-label="Change repository" aria-haspopup="dialog" onclick={() => (choosing = true)}><Icon name="folder" size={22} /></button>
	</TopBar>
	<div class="h-full overflow-y-auto pb-6">
		{#if page.root}
			<div class="px-4 py-3">
				<label class={phone.search}>
					<Icon name="search" size={18} />
					<input class={phone.searchInput} type="search" placeholder="Search files and text" aria-label="Search files and text" autocapitalize="off" autocomplete="off" {...{ autocorrect: 'off' }} spellcheck="false" bind:value={page.words} />
				</label>
			</div>
		{/if}
		{#if page.failed}<p role="alert" class={failed}>{page.failed}</p>{/if}
		{#if page.searching}
			{@const found = page.found}
			{#if found}
				{#if found.names.length}
					<section aria-label="Files">
						<div class={phone.caption}><h2 class={phone.heading}>Files</h2></div>
						<div class={phone.fields}>
							{#each found.names as path (path)}<PhoneRow icon="file" title={nameOf(path)} sub={parent(path) || undefined} href={at(page.root, { file: path })} />{/each}
						</div>
						{#if found.moreNames}<p class={text}>There are more. Type more of the name.</p>{/if}
					</section>
				{/if}
				{#if found.lines.length}
					<section aria-label="Text">
						<div class={phone.caption}><h2 class={phone.heading}>Text</h2></div>
						<div class={phone.fields}>
							{#each found.lines as l (`${l.path}:${l.line}`)}
								<!-- eslint-disable-next-line svelte/no-navigation-without-resolve -- at() resolves the route; only the query differs -->
								<a class={phone.row()} href={at(page.root, { file: l.path, line: l.line })} data-testid="found-line">
									<span class={phone.rowText}>
										<code class="line-clamp-2 font-mono text-[13px] leading-[1.4] [overflow-wrap:anywhere]">{l.text.trim()}</code>
										<span class="{phone.rowSub} [overflow-wrap:anywhere]">{l.path}:{l.line}</span>
									</span>
								</a>
							{/each}
						</div>
						{#if found.moreLines}<p class={text}>There are more. Type more words.</p>{/if}
					</section>
				{/if}
				{#if !found.names.length && !found.lines.length}<EmptyState title="Nothing found" text="Ignored files aren’t searched." />{/if}
			{:else if !page.failed}
				<p class={text} role="status">Searching…</p>
			{/if}
		{:else if page.listed}
			<ul class="border-t border-border" aria-label="Files">
				{#each page.listed.entries as e (e.name)}
					<li>
						<!-- eslint-disable-next-line svelte/no-navigation-without-resolve -- at() resolves the route; only the query differs -->
						<a class={phone.row(true)} href={leadsTo(page.root, page.folder, e)} data-testid="entry">
							<Icon name={e.folder ? 'folder' : 'file'} size={22} class="text-muted-foreground" />
							<span class="{phone.rowText} font-mono text-[14px] [overflow-wrap:anywhere] {e.state === FileGitState.IGNORED ? 'text-muted-foreground' : ''}">{e.name}</span>
							{#if STATES[e.state]}<span class={phone.tag(e.state === FileGitState.NEW ? 'ok' : e.state === FileGitState.CHANGED ? 'warn' : 'muted')}>{STATES[e.state]}</span>{/if}
							{#if e.folder}{@render next()}{/if}
						</a>
					</li>
				{/each}
			</ul>
			{#if page.listed.more}<p class={text}>There are more files than are listed. Search finds the others.</p>{/if}
			{#if !page.listed.entries.length}<EmptyState title="Nothing in this folder" />{/if}
		{:else if page.repos && !page.root}
			<EmptyState title="No repositories yet" text="Add one on Local to browse its files."><a class={phone.btn('primary')} href={resolve('/local')}>Open Local</a></EmptyState>
		{:else if !page.failed}
			<p class={text} role="status">Reading…</p>
		{/if}
	</div>

	<PhoneSheet title="Repository" flush bind:open={choosing}>
		{#each page.places as p (p.path)}
			<PhoneRow title={p.repo} sub={p.main ? p.branch : `${p.branch} · worktree`} href={at(p.path)} onclick={() => (choosing = false)}>
				{#snippet right()}{#if p.path === page.root}<Icon name="check" size={22} /><span class="sr-only">open now</span>{/if}{/snippet}
			</PhoneRow>
		{/each}
	</PhoneSheet>
{/if}

<PhoneSheet title="Leave without saving?" bind:open={() => !!page.leaving, (open: boolean) => void (open || page.stay())}>
	<p class="pb-4 text-muted-foreground">Your edit of {nameOf(page.file)} isn’t saved.</p>
	<div class="grid gap-2.5">
		<button type="button" class={phone.btn('primary')} onclick={page.stay}>Go on editing</button>
		<button type="button" class={phone.btn('danger')} onclick={page.throwAway}>Throw my edit away</button>
	</div>
</PhoneSheet>
