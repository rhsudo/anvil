<!--
	Local on a phone: the repositories, and each one's own page (`?repo=<its path>`) with its branches, where it goes, and
	what starts from it. The behaviour is state.svelte.ts's.
-->
<script lang="ts">
	import { goto } from '$app/navigation';
	import { resolve } from '$app/paths';
	import { EmptyState, Icon, PhoneRow, PhoneSheet, PhoneSwitch, PhoneTextField, phone, press } from '@anvil/design-system';
	import TopBar from '#lib/shell/TopBar.svelte';
	import PhoneNewSession from '#lib/terminal/PhoneNewSession.svelte';
	import { sessions } from '#lib/terminals.svelte.ts';
	import Title from '#lib/Title.svelte';
	import type { LocalRepo, Worktree } from '../../client/anvil/v1/local_pb.ts';
	import type { LocalPage } from './state.svelte.ts';
	import { about, branches, counted, keepHelp, review, trees, uncommitted } from './words.ts';

	let { page }: { page: LocalPage } = $props();

	let menu = $state(false);
	let removing = $state(false);
	let session = $state(false);
	let pull = $state(false);

	const quiet = 'font-sans text-[14px] leading-[1.5] text-muted-foreground';
	const failed = 'px-4 py-2 font-sans text-[14px] text-[var(--ds-danger)] [overflow-wrap:anywhere]';

	function openPull(r: LocalRepo) {
		menu = false;
		page.error = '';
		page.startPull(r);
		pull = true;
	}
	async function remove(r: LocalRepo) {
		if (!(await page.remove(r))) return;
		removing = false;
		await goto(resolve('/local'));
	}
</script>

{#snippet refused()}{#if page.error}<p role="alert" class={failed}>{page.error}</p>{/if}{/snippet}

{#snippet tree(w: Worktree)}
	<li>
		<!-- eslint-disable-next-line svelte/no-navigation-without-resolve -- review() resolves the route; only the query differs -->
		<a class={phone.row()} href={review(w)} data-testid="worktree">
			<Icon name="branch" size={22} class="text-muted-foreground" />
			<span class={phone.rowText}>
				<span class="{phone.rowTitle} font-mono text-[14px] [overflow-wrap:anywhere]">{w.branch || w.label}</span>
				<span class="{phone.rowSub} [overflow-wrap:anywhere]">{[w.label, w.detached && 'detached', w.locked && 'locked', !w.error && about(w)].filter(Boolean).join(' · ')}</span>
				{#if w.error}<span class="block text-[13px] text-[var(--ds-danger)] [overflow-wrap:anywhere]">{w.error}</span>{/if}
			</span>
		</a>
	</li>
{/snippet}

{#if page.path}
	{@const r = page.repo}
	<Title page={r?.name ?? 'Repository'} />
	{#if r}
		<TopBar sub={r.path}>
			<!-- Read again: the frame still draws these as the page is left, and `r` is gone by then. -->
			{#if page.repo}
				{@const { path, name } = page.repo}
				{@const starred = page.starred(path)}
				<button type="button" class={phone.iconBtn} aria-pressed={starred} aria-label="Star {name}: show it on the Overview" onclick={press(() => page.star(path))}><Icon name="star" size={22} class={starred ? 'text-[var(--ds-warning)]' : ''} /></button>
				<button type="button" class={phone.iconBtn} aria-label="More actions" onclick={() => (menu = true)}><Icon name="more" size={22} /></button>
			{/if}
		</TopBar>
		<div class="h-full overflow-y-auto pb-6">
			<div class="{phone.btns} px-4 pt-4">
				<button type="button" class={phone.btn()} onclick={() => (session = true)}><Icon name="terminal" size={18} />Session</button>
				<a class={phone.btn()} href="{resolve('/new-issue')}?repo={encodeURIComponent(r.path)}"><Icon name="plus" size={18} />Issue</a>
			</div>
			{#if !removing && !pull}{@render refused()}{/if}
			{#if r.error}<p role="alert" class={failed}>{r.error}</p>{/if}
			{#if r.fetchError}<p class="px-4 py-2 font-sans text-[14px] text-[var(--ds-warning)] [overflow-wrap:anywhere]">Fetch failed: {r.fetchError}</p>{/if}
			<section aria-label="Branches">
				<div class={phone.caption}><h2 class={phone.heading}>Branches</h2></div>
				<ul class="border-t border-border">{#each r.worktrees as w (w.path)}{@render tree(w)}{/each}</ul>
				{#if r.more.length}
					<details class="border-b border-border">
						<summary class="min-h-11 touch-manipulation px-4 py-3 {quiet}">{r.more.length} more</summary>
						<ul class="border-t border-border">{#each r.more as w (w.path)}{@render tree(w)}{/each}</ul>
					</details>
				{/if}
			</section>
			<section aria-label="Where it goes" data-testid="remotes">
				<div class={phone.caption}><h2 class={phone.heading}>Where it goes</h2></div>
				<div class={phone.fields}>
					<PhoneRow one title={counted(page.openIn(r.path), 'open issue')} href="{resolve('/issues')}#{encodeURIComponent(r.path)}" />
					<PhoneRow title="Pull requests" sub={page.pullsGo(r)} />
					{#each r.remotes as m (m.name)}
						{@const answer = page.pushed[r.path]?.find((p) => p.remote === m.name)}
						<div class={phone.row()}>
							<div class={phone.rowText}>
								<span class={phone.rowTitle}>{m.name}</span>
								<span class="{phone.rowSub} [overflow-wrap:anywhere]">{m.url}</span>
								{#if answer?.error}<p role="alert" class="mt-1 text-[14px] text-[var(--ds-danger)] [overflow-wrap:anywhere]">{m.name}: {answer.error}</p>{:else if answer}<p role="status" class="mt-1 text-[14px] text-[var(--ds-success)]">Pushed to {m.name}</p>{/if}
								{#each page.failedPushes(r).filter((f) => f.remote === m.name) as f (f.base)}<p role="alert" class="mt-1 text-[14px] text-[var(--ds-danger)] [overflow-wrap:anywhere]">{f.base} didn't reach {m.name}: {f.error}</p>{/each}
							</div>
							<button type="button" class={phone.btn('default', true)} aria-label="Push to {m.name}" disabled={page.busy} onclick={press(() => page.push(r, [m.name]))}>Push</button>
						</div>
					{:else}
						<PhoneRow title="No remote" sub="Local only" />
					{/each}
					{#if r.forgejoRepo}
						<PhoneSwitch
							label="Keep pull requests in Anvil"
							help={keepHelp(r)}
							bind:checked={() => page.keepPrs(r), (keep: boolean) => void page.setKeepPrs(r, keep)}
							disabled={page.busy}
						/>
					{/if}
					{#if r.remotes.length}
						<PhoneSwitch
							label="Always sync"
							help="On: Anvil pushes the base and open PR branches as they change. Off: push when you ask."
							bind:checked={() => page.alwaysSync(r), (always: boolean) => void page.setAlwaysSync(r, always)}
							disabled={page.busy}
						/>
					{/if}
				</div>
				{#if r.remotes.length > 1}<div class="px-4 pt-4"><button type="button" class="{phone.btn()} w-full" disabled={page.busy} onclick={press(() => page.push(r, []))}>Push to all remotes</button></div>{/if}
			</section>
		</div>

		<PhoneNewSession bind:open={session} at={r.path} />

		<PhoneSheet title={r.name} flush bind:open={menu}>
			<PhoneRow one icon="pull-request" title="Open a Local pull request" onclick={() => openPull(r)} />
			<PhoneRow
				one
				icon="refresh"
				title="Fetch and refresh"
				disabled={page.busy}
				onclick={press(async () => {
					await page.refresh();
					menu = false;
				})}
			/>
			<PhoneRow
				one
				icon="trash"
				tone="danger"
				title="Remove from Anvil"
				onclick={() => {
					menu = false;
					page.error = '';
					removing = true;
				}}
			/>
		</PhoneSheet>

		<PhoneSheet title="Remove {r.name} from Anvil?" bind:open={removing}>
			<p class={quiet}>Its folder stays on your Mac, with everything in it.</p>
			{@render refused()}
			<div class="{phone.btns} pt-4">
				<button type="button" class={phone.btn()} onclick={() => (removing = false)}>Cancel</button>
				<button type="button" class={phone.btn('danger')} disabled={page.busy} onclick={press(() => remove(r))}>Remove</button>
			</div>
		</PhoneSheet>

		<PhoneSheet title="Open a Local pull request" flush bind:open={pull}>
			<form
				aria-label="Open a Local PR in {r.name}"
				onsubmit={press(() => page.createPull(r))}
			>
				{@render refused()}
				<PhoneTextField literal label="Head branch" suggestions={branches(r)} bind:value={page.pull.head} />
				<PhoneTextField literal label="Base branch" help="The head goes into it." suggestions={branches(r)} bind:value={page.pull.base} />
				<PhoneTextField label="Title" bind:value={page.pull.title} />
				<PhoneTextField label="Description" multiline bind:value={page.pull.body} />
				<div class="px-4 pt-4"><button class="{phone.btn('primary')} w-full" disabled={!page.pullReady}>Open PR</button></div>
			</form>
		</PhoneSheet>
	{:else if page.loading}
		<p class="px-4 py-3 {quiet}" role="status">Reading repositories…</p>
	{:else}
		{@render refused()}
		{#if !page.error}<EmptyState title="This repository isn't in Anvil" text="It was removed, or its folder was added under another path." />{/if}
	{/if}
{:else}
	<Title page="Local" />
	<TopBar sub="{counted(page.repos.length, 'repository', 'repositories')} · {counted(sessions.list.length, 'session')}">
		<button type="button" class={phone.iconBtn} aria-label="Fetch and refresh" disabled={page.busy || !page.repos.length} onclick={press(page.refresh)}><Icon name="refresh" size={22} /></button>
		<button
			type="button"
			class={phone.iconBtn}
			aria-label="Add a repository"
			onclick={() => {
				page.error = '';
				page.adding = true;
			}}><Icon name="plus" size={22} /></button
		>
	</TopBar>
	<div class="h-full overflow-y-auto pb-6">
		{#if !page.adding}{@render refused()}{/if}
		{#if page.loading}
			<p class="px-4 py-3 {quiet}" role="status">Reading repositories…</p>
		{:else if !page.repos.length && !page.error}
			<EmptyState title="No repositories yet" text="Add a checkout's folder to review its branches and uncommitted work without Forgejo." />
		{/if}
		<ul aria-label="Repositories">
			{#each page.repos as r (r.path)}
				<li>
					<a class={phone.row()} href="{resolve('/local')}?repo={encodeURIComponent(r.path)}" data-testid="repository">
						{#if page.starred(r.path)}<Icon name="star" size={22} class="text-[var(--ds-warning)]" /><span class="sr-only">Starred</span>{:else}<Icon name="folder" size={22} class="text-muted-foreground" />{/if}
						<span class={phone.rowText}>
							<span class={phone.rowTitle}>{r.name}</span>
							<span class={phone.rowSub}>{counted(trees(r).length, 'branch', 'branches')} · {counted(page.openIn(r.path), 'open issue')}</span>
							{#if r.error}<span class="block text-[13px] text-[var(--ds-danger)] [overflow-wrap:anywhere]">{r.error}</span>{:else}<span class={phone.rowSub}>{uncommitted(r)}</span>{/if}
							{#if r.fetchError}<span class="block text-[13px] text-[var(--ds-warning)] [overflow-wrap:anywhere]">Fetch failed: {r.fetchError}</span>{/if}
						</span>
					</a>
				</li>
			{/each}
		</ul>
	</div>

	<PhoneSheet title="Add a repository" flush bind:open={page.adding}>
		<form
			onsubmit={press(async () => page.folder.trim() && (await page.add()))}
		>
			{@render refused()}
			<PhoneTextField literal label="Repository folder" help="Its path on the computer Anvil runs on." placeholder="/path/to/a/checkout or ~/…" autocomplete="off" bind:value={page.folder} />
			<div class="px-4 pt-4"><button class="{phone.btn('primary')} w-full" disabled={page.busy || !page.folder.trim()}>Add</button></div>
		</form>
	</PhoneSheet>
{/if}
