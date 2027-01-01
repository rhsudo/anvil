<!--
	Local repositories (G14, the donor's LocalWorkNav): Git checkouts on this machine, each with its worktrees, newest
	activity first, the rest folded under "N more". A worktree opens as a local review. Needs no Forgejo sign-in. A
	repository's issues and goals live on the Goals board; its row links there with its open count. "Open PR" opens a
	Local PR between two of its branches, kept in Anvil only; "Keep pull requests in Anvil" has new goals open theirs there too; "Always sync" pushes its base and open PR branches to its
	remotes after each merge. The behaviour is state.svelte.ts's.
-->
<script lang="ts">
	import Title from '#lib/Title.svelte';
	import { resolve } from '$app/paths';
	import NewIssue from '#lib/NewIssue.svelte';
	import NewTerminal from '#lib/NewTerminal.svelte';
	import { Banner, btn, Checkbox, Icon, IconButton, input, Menu, PaneTitle, press, TextArea, Toolbar } from '@anvil/design-system';
	import { sessions, showInDock } from '#lib/terminals.svelte.ts';
	import type { LocalRepo, Worktree } from '../../client/anvil/v1/local_pb.ts';
	import type { LocalPage } from './state.svelte.ts';
	import { about, branches, keepHelp, review } from './words.ts';

	let { page }: { page: LocalPage } = $props();

	/** Whose form is open: New session's `repo:` or `worktree:` and its folder (a repository's top level is also its main
	 * worktree), New issue's `issue:`, Open PR's `pr:`. */
	let starting = $state('');
	function opened(id: string) {
		starting = '';
		showInDock(id);
	}

	let pushAnchors = $state<Record<string, HTMLElement>>({});
	/** The repository whose Push menu is open. */
	let pushing = $state('');
	const pushItems = (r: LocalRepo) => [
		...r.remotes.map((m) => ({ label: m.name, hint: m.url, onselect: () => page.push(r, [m.name]) })),
		{ separator: true },
		{ label: 'All remotes', onselect: () => page.push(r, []) }
	];

	function openPr(r: LocalRepo) {
		page.startPull(r);
		starting = `pr:${r.path}`;
	}
	async function createPr(r: LocalRepo) {
		if (await page.createPull(r)) starting = '';
	}
</script>

<Title page="Local" />

{#snippet newSession(key: string, path: string)}
	{#if starting === key}
		<div class="basis-full border-b border-[var(--ds-line)] bg-card p-3"><NewTerminal cwd={path} onstarted={opened} oncancel={() => (starting = '')} /></div>
	{/if}
{/snippet}

{#snippet row(w: Worktree)}
	<li class="flex flex-wrap items-center">
		<!-- eslint-disable-next-line svelte/no-navigation-without-resolve -- review() resolves the route; only the query differs -->
		<a href={review(w)} class="flex h-[var(--ds-row-h)] min-w-0 flex-1 items-center gap-2.5 overflow-hidden pl-6 pr-2 hover:bg-muted" data-testid="worktree">
			<span class="flex-none whitespace-nowrap font-mono text-[12px] text-foreground">{w.branch || w.label}</span>
			<span class="min-w-0 truncate font-sans text-[12px] text-muted-foreground">{w.label}</span>
			{#if w.detached}<span class="font-sans text-[12px] text-muted-foreground">detached</span>{/if}
			{#if w.locked}<span class="font-sans text-[12px] text-muted-foreground">locked</span>{/if}
			<span class="ml-auto min-w-0 truncate font-mono text-[12px] text-muted-foreground" title={w.error || about(w)}>
				{#if w.error}<span class="text-[var(--ds-danger)]">{w.error}</span>{:else}{about(w)}{/if}
			</span>
		</a>
		<button type="button" class="rounded-[var(--ds-radius)] px-1.5 font-sans text-[12px] text-muted-foreground hover:bg-muted hover:text-foreground disabled:opacity-45 mr-3" onclick={() => (starting = `worktree:${w.path}`)} aria-label="New session in {w.branch || w.label}">New session</button>
		{@render newSession(`worktree:${w.path}`, w.path)}
	</li>
{/snippet}

<div class="grid h-full min-h-0 grid-cols-[minmax(0,1fr)] grid-rows-[auto_auto_minmax(0,1fr)]">
	<Toolbar title="Local" sub="{page.repos.length} {page.repos.length === 1 ? 'repository' : 'repositories'} · {sessions.list.length} {sessions.list.length === 1 ? 'session' : 'sessions'}">
		<button type="button" class={btn()} aria-expanded={page.adding} onclick={() => (page.adding = !page.adding)}>+ Repository</button>
		<button type="button" class={btn()} disabled={page.busy || !page.repos.length} onclick={press(page.refresh)}>Fetch and refresh</button>
	</Toolbar>

	<div>
		{#if page.adding}
			<form class="flex items-center gap-1.5 border-b border-[var(--ds-line)] bg-card px-3 py-2" onsubmit={press(async () => page.folder.trim() && (await page.add()))}>
				<!-- svelte-ignore a11y_autofocus -->
				<input class="{input} w-[320px] min-w-0" placeholder="/path/to/a/checkout or ~/…" bind:value={page.folder} aria-label="Repository folder" autofocus />
				<button type="button" class={btn()} disabled={page.busy} onclick={press(page.pick)}>Choose folder…</button>
				<button class={btn('primary')} disabled={page.busy || !page.folder.trim()}>Add</button>
				<button type="button" class="{btn('ghost')} ml-auto" onclick={() => (page.adding = false)}>Cancel</button>
			</form>
		{/if}
	</div>

	<div class="grid min-h-0 grid-cols-[minmax(0,1fr)]">
		<div class="grid min-h-0 grid-rows-[auto_minmax(0,1fr)]">
			<PaneTitle title="Repositories" count={page.repos.length} />
			<div class="min-h-0 overflow-y-auto pb-6">
				{#if page.error}<p role="alert" class="m-0 px-3 py-2 font-sans text-[12px] text-[var(--ds-danger)]">{page.error}</p>{/if}
				{#if page.loading}
					<p class="m-0 px-3 py-3 font-sans text-[12px] text-muted-foreground" role="status">Reading repositories…</p>
				{:else if !page.repos.length}
					<p class="m-0 px-3 py-3 font-sans text-[12px] text-muted-foreground">No repositories yet. Add a checkout's folder to review its branches and uncommitted work without Forgejo.</p>
				{/if}

				{#each page.repos as r, i (r.path)}
					<section aria-label={r.name}>
						<header class="flex h-11 items-center gap-2.5 border-b border-border bg-[var(--ds-panel)] px-3">
							<button
								type="button"
								class="-mr-1 flex-none rounded-[var(--ds-radius)] p-0.5 hover:bg-muted {page.starred(r.path) ? 'text-[var(--ds-warning)]' : 'text-muted-foreground'}"
								aria-pressed={page.starred(r.path)}
								aria-label="Star {r.name}: show it on the Overview"
								title="Star: show it on the Overview"
								onclick={press(() => page.star(r.path))}><Icon name="star" size={13} /></button
							>
							<h2 class="m-0 font-sans text-[13px] font-medium text-foreground">{r.name}</h2>
							<span class="min-w-0 truncate font-mono text-[12px] text-muted-foreground" title={r.path}>{r.path}</span>
							<span class="ml-auto flex flex-none items-center gap-2">
								<a class="mr-1 font-sans text-[12px] text-muted-foreground hover:text-foreground hover:underline" href="{resolve('/issues')}#{encodeURIComponent(r.path)}">{page.openIn(r.path)} open {page.openIn(r.path) === 1 ? 'issue' : 'issues'}</a>
								<button type="button" class={btn('ghost')} onclick={() => (starting = `repo:${r.path}`)} aria-label="New session in {r.name}">New session</button>
								<button type="button" class={btn('ghost')} onclick={() => (starting = `issue:${r.path}`)} aria-label="New issue in {r.name}">New issue</button>
								<button type="button" class={btn('ghost')} onclick={() => openPr(r)} aria-label="Open PR in {r.name}">Open PR</button>
								<IconButton icon="trash" label="Remove {r.name} from Anvil (its folder stays)" disabled={page.busy} onclick={press(() => page.remove(r))} />
							</span>
						</header>
						<div class="flex min-h-10 items-center gap-3 border-b border-[var(--ds-line)] px-3 font-sans text-[12px] text-muted-foreground" data-testid="remotes">
							{#each r.remotes as m (m.name)}<span class="text-foreground" title={m.url}>{m.name}</span>{:else}<span>No remote · Local only</span>{/each}
							<span>PRs: {page.pullsGo(r)}</span>
							{#if r.forgejoRepo}
								<Checkbox
									class="ml-auto gap-1.5 text-[12px]"
									aria-describedby="keep-{i}"
									checked={page.keepPrs(r)}
									disabled={page.busy}
									onchange={(keep: boolean) => page.setKeepPrs(r, keep)}>Keep pull requests in Anvil</Checkbox
								>
							{/if}
							{#if r.remotes.length}
								<Checkbox
									class="{r.forgejoRepo ? '' : 'ml-auto'} gap-1.5 text-[12px]"
									title="On: Anvil pushes the base and open PR branches as they change. Off: push when you ask."
									checked={page.alwaysSync(r)}
									disabled={page.busy}
									onchange={(always: boolean) => page.setAlwaysSync(r, always)}>Always sync</Checkbox
								>
							{/if}
							{#if r.remotes.length === 1}
								<button type="button" class="{btn('ghost')}" disabled={page.busy} onclick={press(() => page.push(r, [r.remotes[0].name]))}>Push to {r.remotes[0].name}</button>
							{:else if r.remotes.length}
								<button type="button" class={btn('ghost')} bind:this={pushAnchors[r.path]} aria-haspopup="menu" disabled={page.busy} onclick={() => (pushing = r.path)}>Push</button>
								<Menu bind:open={() => pushing === r.path, (o) => (pushing = o ? r.path : '')} anchor={pushAnchors[r.path]} align="end" items={pushItems(r)} />
							{/if}
						</div>
						{#if r.forgejoRepo}<p id="keep-{i}" class="m-0 border-b border-[var(--ds-line)] px-3 py-1.5 font-sans text-[12px] text-muted-foreground">{keepHelp(r)}</p>{/if}
						{#each page.pushed[r.path] ?? [] as p (p.remote)}
							{#if p.error}<Banner tone="danger" icon="alert">{p.remote}: {p.error}</Banner>{:else}<Banner tone="info" icon="check">Pushed to {p.remote}</Banner>{/if}
						{/each}
						{#each page.failedPushes(r) as f (`${f.remote} ${f.base}`)}
							<Banner tone="danger" icon="alert">{f.base} didn't reach {f.remote}: {f.error}</Banner>
						{/each}
						{@render newSession(`repo:${r.path}`, r.path)}
						{#if starting === `pr:${r.path}`}
							<form class="flex flex-col gap-1.5 border-b border-[var(--ds-line)] bg-card p-3" aria-label="Open a Local PR in {r.name}" onsubmit={press(() => createPr(r))}>
								<div class="flex items-center gap-1.5">
									<input class="{input} w-[200px]" list="branches-{r.name}" placeholder="head branch" bind:value={page.pull.head} aria-label="Head branch" />
									<span class="font-sans text-[12px] text-muted-foreground">into</span>
									<input class="{input} w-[200px]" list="branches-{r.name}" placeholder="base branch" bind:value={page.pull.base} aria-label="Base branch" />
									<datalist id="branches-{r.name}">
										{#each branches(r) as b (b)}<option value={b}></option>{/each}
									</datalist>
								</div>
								<input class="{input} w-full" placeholder="Title" bind:value={page.pull.title} aria-label="Title" />
								<TextArea bind:value={page.pull.body} placeholder="Description" rows={3} />
								<div class="flex items-center gap-1.5">
									<button class={btn('primary')} disabled={!page.pullReady}>Open PR</button>
									<button type="button" class={btn('ghost')} onclick={() => (starting = '')}>Cancel</button>
								</div>
							</form>
						{/if}
						{#if starting === `issue:${r.path}`}
							<div class="border-b border-[var(--ds-line)] bg-card p-3"><NewIssue cwd={r.path} onstarted={opened} oncancel={() => (starting = '')} /></div>
						{/if}
						{#if r.error}<p role="alert" class="m-0 px-6 py-2 font-sans text-[12px] text-[var(--ds-danger)]">{r.error}</p>{/if}
						{#if r.fetchError}<p class="m-0 px-6 py-2 font-sans text-[12px] text-[var(--ds-warning)]">Fetch failed: {r.fetchError}</p>{/if}
						<ul class="m-0 list-none border-b border-[var(--ds-line)] p-0">
							{#each r.worktrees as w (w.path)}{@render row(w)}{/each}
						</ul>
						{#if r.more.length}
							<details class="border-b border-[var(--ds-line)]">
								<summary class="cursor-pointer py-1.5 pl-6 font-sans text-[12px] text-muted-foreground">{r.more.length} more</summary>
								<ul class="m-0 list-none p-0">
									{#each r.more as w (w.path)}{@render row(w)}{/each}
								</ul>
							</details>
						{/if}
					</section>
				{/each}
			</div>
		</div>
	</div>
</div>
