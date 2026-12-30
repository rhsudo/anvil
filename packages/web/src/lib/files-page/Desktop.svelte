<!--
	Files on a computer: the folder and the search at the left, the open file beside them. VS Code stays the editor; this page
	is for a look and a small edit in any browser. The behaviour is state.svelte.ts's.
-->
<script lang="ts">
	import { goto } from '$app/navigation';
	import { resolve } from '$app/paths';
	import { btn, EmptyState, Icon, press, SearchField, SegmentedControl, SelectField, Sheet, Toolbar } from '@anvil/design-system';
	import { appearance, saveAppearance, versions, wholeFile } from '#lib/diff.svelte.ts';
	import Title from '#lib/Title.svelte';
	import { FileGitState } from '../../client/anvil/v1/files_pb.ts';
	import EditBox from './EditBox.svelte';
	import Formatted from './Formatted.svelte';
	import type { FilesPage } from './state.svelte.ts';
	import { at, leadsTo, nameOf, parent, STATES, whatIs } from './words.ts';

	let { page }: { page: FilesPage } = $props();

	/** Which version shows, when there are two. */
	let version = $state('both');

	const text = 'm-0 px-3 py-2 font-sans text-[12px] text-muted-foreground [overflow-wrap:anywhere]';
	const failed = 'm-0 px-3 py-2 font-sans text-[12px] text-[var(--ds-danger)] [overflow-wrap:anywhere]';
	const row = 'flex min-h-[var(--ds-row-h)] items-center gap-2 px-3 py-0.5 font-mono text-[12px] text-foreground hover:bg-muted aria-[current=page]:bg-muted';
	const code = 'min-h-0 flex-1 overflow-y-auto bg-[#0a0a0a]';
	const tone = (s: FileGitState) => (s === FileGitState.NEW ? 'text-[var(--ds-success)]' : s === FileGitState.CHANGED ? 'text-[var(--ds-warning)]' : 'text-muted-foreground');

	function wrap() {
		appearance.wrap = !appearance.wrap;
		saveAppearance();
	}
</script>

<Title page={page.file ? nameOf(page.file) : 'Files'} />

<div class="grid h-full min-h-0 grid-cols-[minmax(0,1fr)] grid-rows-[auto_minmax(0,1fr)]">
	<Toolbar title="Files" sub={page.file || page.folder}>
		{#if page.places.length}
			<!-- eslint-disable svelte/no-navigation-without-resolve -- at() resolves the route; only the query differs -->
			<SelectField
				ariaLabel="Repository"
				compact
				options={page.places.map((p) => ({ value: p.path, label: `${p.repo} · ${p.branch}` }))}
				value={page.root}
				onchange={(root: string) => void goto(at(root))}
			/>
			<!-- eslint-enable svelte/no-navigation-without-resolve -->
		{/if}
		<button type="button" class={btn()} aria-pressed={appearance.wrap} onclick={wrap}>Wrap long lines</button>
	</Toolbar>

	{#if page.repos && !page.root}
		<EmptyState title="No repositories yet" text="Add one on Local to browse its files."><a class={btn('primary')} href={resolve('/local')}>Open Local</a></EmptyState>
	{:else}
		<div class="grid min-h-0 grid-cols-[320px_minmax(0,1fr)]">
			<div class="grid min-h-0 grid-rows-[auto_minmax(0,1fr)] border-r border-[var(--ds-line)]">
				<div class="border-b border-[var(--ds-line)] p-2"><SearchField label="Search files and text" placeholder="Search files and text" width="100%" bind:value={page.words} /></div>
				<div class="min-h-0 overflow-y-auto pb-6">
					{#if page.failed}<p role="alert" class={failed}>{page.failed}</p>{/if}
					<!-- eslint-disable svelte/no-navigation-without-resolve -- at() resolves the route; only the query differs -->
					{#if page.searching}
						{@const found = page.found}
						{#if found}
							{#each found.names as path (path)}
								<a class={row} href={at(page.root, { file: path })} aria-current={path === page.file && !page.line ? 'page' : undefined}><Icon name="file" size={13} /><span class="min-w-0 [overflow-wrap:anywhere]">{path}</span></a>
							{/each}
							{#if found.moreNames}<p class={text}>There are more files. Type more of the name.</p>{/if}
							{#each found.lines as l (`${l.path}:${l.line}`)}
								<a class="block border-t border-[var(--ds-line)] px-3 py-1.5 hover:bg-muted aria-[current=page]:bg-muted" href={at(page.root, { file: l.path, line: l.line })} aria-current={l.path === page.file && l.line === page.line ? 'page' : undefined} data-testid="found-line">
									<code class="block truncate font-mono text-[12px]">{l.text.trim()}</code>
									<span class="block truncate font-sans text-[12px] text-muted-foreground">{l.path}:{l.line}</span>
								</a>
							{/each}
							{#if found.moreLines}<p class={text}>There are more lines. Type more words.</p>{/if}
							{#if !found.names.length && !found.lines.length}<p class={text}>Nothing found. Ignored files aren’t searched.</p>{/if}
						{:else if !page.failed}<p class={text} role="status">Searching…</p>{/if}
					{:else if page.listed}
						{#if page.folder}<a class={row} href={at(page.root, { folder: parent(page.folder) })} aria-label="Up to {parent(page.folder) || 'the first folder'}"><Icon name="arrow-up" size={13} />..</a>{/if}
						<ul aria-label="Files">
							{#each page.listed.entries as e (e.name)}
								<li>
									<a class={row} href={leadsTo(page.root, page.folder, e)} aria-current={!e.folder && nameOf(page.file) === e.name ? 'page' : undefined} data-testid="entry">
										<Icon name={e.folder ? 'folder' : 'file'} size={13} class="flex-none text-muted-foreground" />
										<span class="min-w-0 flex-1 truncate {e.state === FileGitState.IGNORED ? 'text-muted-foreground' : ''}">{e.name}</span>
										{#if STATES[e.state]}<span class="flex-none font-sans {tone(e.state)}">{STATES[e.state]}</span>{/if}
									</a>
								</li>
							{/each}
						</ul>
						{#if page.listed.more}<p class={text}>There are more files than are listed. Search finds the others.</p>{/if}
						{#if !page.listed.entries.length}<p class={text}>Nothing in this folder.</p>{/if}
					{:else if !page.failed}<p class={text} role="status">Reading…</p>{/if}
					<!-- eslint-enable svelte/no-navigation-without-resolve -->
				</div>
			</div>

			<div class="flex min-h-0 flex-col">
				{#if page.file}
					<div class="flex min-h-9 flex-none items-center gap-1.5 border-b border-[var(--ds-line)] px-3 py-1">
						<b class="min-w-0 truncate font-mono text-[12px] font-[550]">{nameOf(page.file)}</b>
						<span class="flex-1 font-sans text-[12px] text-muted-foreground">
							{#if page.dirty}Not saved{:else if page.saved}<span role="status" class="text-[var(--ds-success)]">Saved, not committed</span>{/if}
						</span>
						{#if !page.conflict && page.editing}
							<button type="button" class={btn('ghost')} onclick={page.cancel}>Cancel</button>
							<button type="button" class={btn('primary')} disabled={page.saving || !page.dirty} onclick={press(page.save)}>{page.saving ? 'Saving…' : 'Save'}</button>
						{:else if page.editable && !page.conflict}
							{#if page.markdown}<button type="button" class={btn()} aria-label="Raw text" aria-pressed={page.raw} onclick={page.toggleRaw}>Raw</button>{/if}
							<button type="button" class={btn()} onclick={page.edit}>Edit</button>
						{/if}
					</div>
					{#if page.error}<p role="alert" class={failed}>{page.error}{#if !page.editing} <button type="button" class="underline" onclick={page.again}>Try again</button>{/if}</p>{/if}
					{#if page.unkept}<p role="alert" class={failed}>This browser has no room to keep the edit. Save it before you leave.</p>{/if}
					{#if page.conflict}
						{@const now = page.conflict.now}
						<div class="flex min-h-0 flex-1 flex-col" role="region" aria-label="Two versions">
							<p class={text} role="status">
								{#if !now}This file was deleted on the Mac after you opened it. Nothing is saved yet.
								{:else if page.keepable}This file changed on the Mac after you opened it. Nothing is saved yet. In red, what is on the Mac; in green, yours.
								{:else}This file changed on the Mac, and yours can’t go over it: it is now {whatIs(page.file, now).toLowerCase()}.{/if}
							</p>
							<div class="flex flex-none items-center gap-1.5 px-3 pb-2">
								<button type="button" class={btn('primary')} onclick={page.goOn}>Go on editing</button>
								{#if page.keepable}<button type="button" class={btn()} disabled={page.saving} onclick={press(page.keepMine)}>Keep mine</button>{/if}
								<button type="button" class={btn()} disabled={page.saving} onclick={page.takeTheirs}>{now ? 'Take the Mac’s' : 'Leave it deleted'}</button>
								<span class="flex-1"></span>
								{#if now && page.keepable}<SegmentedControl label="Version" items={[{ id: 'both', label: 'Compared' }, { id: 'mac', label: 'On the Mac' }, { id: 'yours', label: 'Yours' }]} bind:value={version} />{/if}
							</div>
							{#if now && page.keepable && version === 'both'}
								<div class={code} data-testid="versions" {@attach versions({ name: page.file, old: now.text, text: page.draft, wrap: appearance.wrap })}></div>
							{:else}
								<div class={code} data-testid="versions" {@attach wholeFile({ name: page.file, text: now && page.keepable && version === 'mac' ? now.text : page.draft, wrap: appearance.wrap })}></div>
							{/if}
						</div>
					{:else if page.editing}
						<div class="min-h-0 flex-1"><EditBox {page} wrap={appearance.wrap} size="text-[13px]" /></div>
					{:else if page.markdown && !page.raw}
						<Formatted {page} />
					{:else if page.contents && page.editable}
						<div class={code} data-testid="file" {@attach wholeFile({ name: page.file, text: page.contents.text, wrap: appearance.wrap, line: page.line })}></div>
					{:else if page.contents}
						<EmptyState title={whatIs(page.file, page.contents)} text="It can’t be shown here." />
					{:else if !page.error}
						<p class={text} role="status">Reading…</p>
					{/if}
				{:else}
					<EmptyState title="No file is open" text="Choose one from the list, or search." />
				{/if}
			</div>
		</div>
	{/if}
</div>

<Sheet title="Leave without saving?" bind:open={() => !!page.leaving, (open: boolean) => void (open || page.stay())}>
	<p class="m-0 font-sans text-[13px]">Your edit of {nameOf(page.file)} isn’t saved.</p>
	{#snippet footer()}
		<button type="button" class={btn('danger')} onclick={page.throwAway}>Throw my edit away</button>
		<button type="button" class={btn('primary')} onclick={page.stay}>Go on editing</button>
	{/snippet}
</Sheet>
