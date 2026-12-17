<!--
	Local repositories (G14, the donor's LocalWorkNav): Git checkouts on this machine, each with its worktrees, newest
	activity first, the rest folded under "N more". A worktree opens as a local review. Needs no Forgejo sign-in. A
	repository's issues and goals live on the Goals board; its row links there with its open count. "Open PR" opens a
	Local PR between two of its branches, kept in Anvil only; "Always sync" pushes its base and open PR branches to its
	remotes after each merge.
-->
<script lang="ts">
	import { onMount } from 'svelte';
	import { goto } from '$app/navigation';
	import { resolve } from '$app/paths';
	import { ConnectError } from '@connectrpc/connect';
	import { issue, itsaplan as itsaplanApi, local } from '#lib/api.ts';
	import ItsaplanLink from '#lib/ItsaplanLink.svelte';
	import { itsaplan } from '#lib/itsaplan.svelte.ts';
	import type { ItsaplanLink as Link } from '../../client/anvil/v1/itsaplan_pb.ts';
	import NewIssue from '#lib/NewIssue.svelte';
	import NewTerminal from '#lib/NewTerminal.svelte';
	import { Banner, btn, CheckboxField, Icon, input, Menu, PaneTitle, TextArea, Toolbar } from '@anvil/design-system';
	import { starred, toggleStar } from '#lib/starred.svelte.ts';
	import { sessions, showInDock } from '#lib/terminals.svelte.ts';
	import type { LocalRepo, RemotePush, Worktree } from '../../client/anvil/v1/local_pb.ts';
	import type { Issue } from '../../client/anvil/v1/issue_pb.ts';

	let repos = $state<LocalRepo[]>([]);
	let loading = $state(true);
	let busy = $state(false);
	let error = $state('');
	let folder = $state('');
	/** Whose New session form is open: `repo:` or `worktree:` and its folder (a repository's top level is also its main
	 * worktree). */
	let starting = $state('');
	function opened(id: string) {
		starting = '';
		showInDock(id);
	}

	async function run(work: () => Promise<LocalRepo[] | void>) {
		busy = true;
		error = '';
		try {
			const r = await work();
			repos = r ?? (await local.getLocal({})).repos;
		} catch (e) {
			error = ConnectError.from(e).rawMessage;
		} finally {
			busy = loading = false;
		}
	}
	onMount(() => void run(async () => {}));

	// Push on request: what Always sync would send, to one remote or all; each remote's result, by repository.
	let pushed = $state<Record<string, RemotePush[]>>({});
	let pushAnchors = $state<Record<string, HTMLElement>>({});
	let pushing = $state('');
	function push(r: LocalRepo, remotes: string[]) {
		pushing = '';
		void run(async () => {
			pushed[r.path] = (await local.pushRepo({ path: r.path, remotes })).results;
		});
	}
	const pushItems = (r: LocalRepo) => [
		...r.remotes.map((m) => ({ label: m.name, hint: m.url, onselect: () => push(r, [m.name]) })),
		{ separator: true },
		{ label: 'All remotes', onselect: () => push(r, []) }
	];

	// A repository's open issues, counted: the list itself is its swimlane on the Goals board.
	let issues = $state<Issue[]>([]);
	onMount(() => {
		issue.listIssues({}).then((r) => (issues = r.issues), () => {});
	});
	// Each repository's itsaplan project, while signed in to itsaplan.
	let links = $state<Link[]>([]);
	const loadLinks = () => void itsaplanApi.listLinks({}).then((r) => (links = r.links), () => {});
	$effect(() => {
		if (itsaplan.status?.signedIn) loadLinks();
	});
	const openIn = (path: string) => issues.filter((i) => i.cwd === path && (i.state === 'open' || i.state === 'in_progress')).length;
	// The add-repository form, behind its button.
	let adding = $state(false);

	function add(e: SubmitEvent) {
		e.preventDefault();
		const path = folder.trim();
		if (!path) return;
		void run(async () => {
			await local.addRepo({ path });
			folder = '';
			adding = false;
		});
	}

	/** The system's folder dialog (the server opens it: a page cannot learn a folder's path); the choice is added. */
	function pick() {
		void run(async () => {
			const { path } = await local.pickFolder({});
			if (path) await local.addRepo({ path });
			adding = false;
		});
	}

	// The Open PR form: one repository's at a time (`starting` is `pr:<path>`).
	let pull = $state({ head: '', base: '', title: '', body: '' });
	function openPr(r: LocalRepo) {
		const branch = r.worktrees.find((w) => !w.main && w.branch)?.branch ?? '';
		pull = { head: branch, base: r.defaultBranch.replace(/^[^/]+\//, ''), title: '', body: '' };
		starting = `pr:${r.path}`;
	}
	function createPr(e: SubmitEvent, r: LocalRepo) {
		e.preventDefault();
		void run(async () => {
			const made = await local.createLocalPr({ path: r.path, ...pull });
			starting = '';
			// eslint-disable-next-line svelte/no-navigation-without-resolve -- the route is resolved; only the query differs
			await goto(`${resolve('/local/pr')}?${new URLSearchParams({ path: made.path, n: String(made.number) })}`);
		});
	}
	const branches = (r: LocalRepo) => [...new Set([...r.worktrees, ...r.more].map((w) => w.branch).filter(Boolean))];

	const review = (w: Worktree) => `${resolve('/local/review')}?${new URLSearchParams({ path: w.path })}`;
	function age(ms: bigint) {
		if (!ms) return '';
		const min = Math.round((Date.now() - Number(ms)) / 60000);
		if (min < 60) return `${Math.max(min, 1)} min ago`;
		if (min < 60 * 24) return `${Math.round(min / 60)} h ago`;
		return `${Math.round(min / (60 * 24))} d ago`;
	}
</script>

<svelte:head><title>Local · Anvil</title></svelte:head>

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
			<span class="ml-auto min-w-0 truncate font-mono text-[12px] text-muted-foreground" title={w.error || `${w.summary}${w.summary && w.activityMs ? ' · ' : ''}${age(w.activityMs)}`}>
				{#if w.error}<span class="text-[var(--ds-danger)]">{w.error}</span>{:else}{w.summary}{w.summary && w.activityMs ? ' · ' : ''}{age(w.activityMs)}{/if}
			</span>
		</a>
		<button type="button" class="rounded-[var(--ds-radius)] px-1.5 font-sans text-[12px] text-muted-foreground hover:bg-muted hover:text-foreground disabled:opacity-45 mr-3" onclick={() => (starting = `worktree:${w.path}`)} aria-label="New session in {w.branch || w.label}">New session</button>
		{@render newSession(`worktree:${w.path}`, w.path)}
	</li>
{/snippet}

<div class="grid h-full min-h-0 grid-cols-[minmax(0,1fr)] grid-rows-[auto_auto_minmax(0,1fr)]">
	<Toolbar title="Local" sub="{repos.length} {repos.length === 1 ? 'repository' : 'repositories'} · {sessions.list.length} {sessions.list.length === 1 ? 'session' : 'sessions'}">
		<button type="button" class={btn()} aria-expanded={adding} onclick={() => (adding = !adding)}>+ Repository</button>
		<button type="button" class={btn()} disabled={busy || !repos.length} onclick={() => run(async () => (await local.refreshLocal({})).repos)}>Fetch and refresh</button>
	</Toolbar>

	<div>
		{#if adding}
			<form class="flex items-center gap-1.5 border-b border-[var(--ds-line)] bg-card px-3 py-2" onsubmit={add}>
				<!-- svelte-ignore a11y_autofocus -->
				<input class="{input} w-[320px] min-w-0" placeholder="/path/to/a/checkout or ~/…" bind:value={folder} aria-label="Repository folder" autofocus />
				<button type="button" class={btn()} disabled={busy} onclick={pick}>Choose folder…</button>
				<button class={btn('primary')} disabled={busy || !folder.trim()}>Add</button>
				<button type="button" class="{btn('ghost')} ml-auto" onclick={() => (adding = false)}>Cancel</button>
			</form>
		{/if}
	</div>

	<div class="grid min-h-0 grid-cols-[minmax(0,1fr)]">
		<div class="grid min-h-0 grid-rows-[auto_minmax(0,1fr)]">
			<PaneTitle title="Repositories" count={repos.length} />
			<div class="min-h-0 overflow-y-auto pb-6">
				{#if error}<p role="alert" class="m-0 px-3 py-2 font-sans text-[12px] text-[var(--ds-danger)]">{error}</p>{/if}
				{#if loading}
					<p class="m-0 px-3 py-3 font-sans text-[12px] text-muted-foreground" role="status">Reading repositories…</p>
				{:else if !repos.length}
					<p class="m-0 px-3 py-3 font-sans text-[12px] text-muted-foreground">No repositories yet. Add a checkout's folder to review its branches and uncommitted work without Forgejo.</p>
				{/if}

				{#each repos as r (r.path)}
					<section aria-label={r.name}>
						<header class="flex h-8 items-center gap-2.5 border-b border-border bg-[var(--ds-panel)] px-3">
							<button
								type="button"
								class="-mr-1 flex-none rounded-[var(--ds-radius)] p-0.5 hover:bg-muted {starred.paths.includes(r.path) ? 'text-[var(--ds-warning)]' : 'text-muted-foreground'}"
								aria-pressed={starred.paths.includes(r.path)}
								aria-label="Star {r.name}: show it on the Overview"
								title="Star: show it on the Overview"
								onclick={() => toggleStar(r.path)}><Icon name="star" size={13} /></button
							>
							<h2 class="m-0 font-sans text-[13px] font-medium text-foreground">{r.name}</h2>
							<span class="min-w-0 truncate font-mono text-[12px] text-muted-foreground" title={r.path}>{r.path}</span>
							<span class="ml-auto flex flex-none items-center gap-0.5">
								<a class="rounded-[var(--ds-radius)] px-1.5 font-sans text-[12px] text-muted-foreground hover:bg-muted hover:text-foreground" href="{resolve('/goals')}#{encodeURIComponent(r.path)}">{openIn(r.path)} open {openIn(r.path) === 1 ? 'issue' : 'issues'}</a>
								<button type="button" class="rounded-[var(--ds-radius)] px-1.5 font-sans text-[12px] text-muted-foreground hover:bg-muted hover:text-foreground disabled:opacity-45" onclick={() => openPr(r)} aria-label="Open PR in {r.name}">Open PR</button>
								<span class="px-1.5">
									<CheckboxField
										layout="row"
										label="Always sync"
										help="Off: push when you ask"
										checked={r.alwaysSync}
										disabled={busy}
										onchange={(always: boolean) => run(() => local.setAlwaysSync({ path: r.path, always }).then(() => {}))}
									/>
								</span>
								<button type="button" class="rounded-[var(--ds-radius)] px-1.5 font-sans text-[12px] text-muted-foreground hover:bg-muted hover:text-foreground disabled:opacity-45" onclick={() => (starting = `issue:${r.path}`)} aria-label="New issue in {r.name}">New issue</button>
								<button type="button" class="rounded-[var(--ds-radius)] px-1.5 font-sans text-[12px] text-muted-foreground hover:bg-muted hover:text-foreground disabled:opacity-45" onclick={() => (starting = `repo:${r.path}`)} aria-label="New session in {r.name}">New session</button>
								{#if itsaplan.status?.signedIn}<ItsaplanLink path={r.path} name={r.name} link={links.find((l) => l.path === r.path)} onchange={loadLinks} />{/if}
								<button type="button" class="rounded-[var(--ds-radius)] px-1.5 font-sans text-[12px] text-muted-foreground hover:bg-muted hover:text-foreground disabled:opacity-45" disabled={busy} onclick={() => run(() => local.removeRepo({ path: r.path }).then(() => {}))}>Remove</button>
							</span>
						</header>
						<div class="flex min-h-7 items-center gap-3 border-b border-[var(--ds-line)] px-3 font-sans text-[12px] text-muted-foreground" data-testid="remotes">
							{#each r.remotes as m (m.name)}<span class="text-foreground" title={m.url}>{m.name}</span>{:else}<span>No remote · Local only</span>{/each}
							<span>PRs: {r.forgejoRepo ? `Forgejo · ${r.forgejoRepo}` : 'Local'}</span>
							{#if r.remotes.length === 1}
								<button type="button" class="{btn('ghost')} ml-auto" disabled={busy} onclick={() => push(r, [r.remotes[0].name])}>Push to {r.remotes[0].name}</button>
							{:else if r.remotes.length}
								<button type="button" class="{btn('ghost')} ml-auto" bind:this={pushAnchors[r.path]} aria-haspopup="menu" disabled={busy} onclick={() => (pushing = r.path)}>Push</button>
								<Menu bind:open={() => pushing === r.path, (o) => (pushing = o ? r.path : '')} anchor={pushAnchors[r.path]} align="end" items={pushItems(r)} />
							{/if}
						</div>
						{#each pushed[r.path] ?? [] as p (p.remote)}
							{#if p.error}<Banner tone="danger" icon="alert">{p.remote}: {p.error}</Banner>{:else}<Banner tone="info" icon="check">Pushed to {p.remote}</Banner>{/if}
						{/each}
						{@render newSession(`repo:${r.path}`, r.path)}
						{#if starting === `pr:${r.path}`}
							<form class="flex flex-col gap-1.5 border-b border-[var(--ds-line)] bg-card p-3" aria-label="Open a Local PR in {r.name}" onsubmit={(e) => createPr(e, r)}>
								<div class="flex items-center gap-1.5">
									<input class="{input} w-[200px]" list="branches-{r.name}" placeholder="head branch" bind:value={pull.head} aria-label="Head branch" />
									<span class="font-sans text-[12px] text-muted-foreground">into</span>
									<input class="{input} w-[200px]" list="branches-{r.name}" placeholder="base branch" bind:value={pull.base} aria-label="Base branch" />
									<datalist id="branches-{r.name}">
										{#each branches(r) as b (b)}<option value={b}></option>{/each}
									</datalist>
								</div>
								<input class="{input} w-full" placeholder="Title" bind:value={pull.title} aria-label="Title" />
								<TextArea bind:value={pull.body} placeholder="Description" rows={3} />
								<div class="flex items-center gap-1.5">
									<button class={btn('primary')} disabled={busy || !pull.head.trim() || !pull.base.trim() || !pull.title.trim()}>Open PR</button>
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
