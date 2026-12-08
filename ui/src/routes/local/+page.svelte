<!--
	Local repositories (G14, the donor's LocalWorkNav): Git checkouts on this machine, each with its worktrees, newest
	activity first, the rest folded under "N more". A worktree opens as a local review. Needs no Forgejo sign-in.
-->
<script lang="ts">
	import { onMount } from 'svelte';
	import { resolve } from '$app/paths';
	import { ConnectError } from '@connectrpc/connect';
	import { goto } from '$app/navigation';
	import { goal, issue, local } from '#lib/api.ts';
	import GoalList from '#lib/GoalList.svelte';
	import NewIssue from '#lib/NewIssue.svelte';
	import NewTerminal from '#lib/NewTerminal.svelte';
	import TerminalList from '#lib/TerminalList.svelte';
	import { btn, input, PaneTitle, Toolbar } from '@anvil/design-system';
	import { sessions } from '#lib/terminals.svelte.ts';
	import type { LocalRepo, Worktree } from '../../client/anvil/v1/local_pb.ts';
	import type { Issue } from '../../client/anvil/v1/issue_pb.ts';
	import type { Goal } from '../../client/anvil/v1/goal_pb.ts';

	let repos = $state<LocalRepo[]>([]);
	let loading = $state(true);
	let busy = $state(false);
	let error = $state('');
	let folder = $state('');
	/** Whose New session form is open: `repo:` or `worktree:` and its folder (a repository's top level is also its main
	 * worktree). */
	let starting = $state('');
	function opened(id: string) {
		// eslint-disable-next-line svelte/no-navigation-without-resolve -- the route is resolved; only the query differs
		void goto(`${resolve('/local/terminal')}?id=${encodeURIComponent(id)}`);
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

	// Issues from New issue sessions, under the repository they were made in.
	let issues = $state<Issue[]>([]);
	onMount(() => {
		issue.listIssues({}).then((r) => (issues = r.issues), () => {});
	});
	const issuesIn = (path: string) => issues.filter((i) => i.cwd === path);
	// Goals set up from those issues (goals/group-sessions).
	let goals = $state<Goal[]>([]);
	onMount(() => {
		goal.listGoals({}).then((r) => (goals = r.goals), () => {});
	});
	const goalsIn = (path: string) => goals.filter((g) => g.cwd === path);
	const issueLink = (i: Issue) => `${resolve('/local/issue')}?id=${encodeURIComponent(i.id)}`;

	function add(e: SubmitEvent) {
		e.preventDefault();
		const path = folder.trim();
		if (!path) return;
		void run(async () => {
			await local.addRepo({ path });
			folder = '';
		});
	}

	/** The system's folder dialog (the server opens it: a page cannot learn a folder's path); the choice is added. */
	function pick() {
		void run(async () => {
			const { path } = await local.pickFolder({});
			if (path) await local.addRepo({ path });
		});
	}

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
		<div class="basis-full border-b border-[var(--ds-line)] bg-card p-3"><NewTerminal cwd={path} offerRepo onstarted={opened} oncancel={() => (starting = '')} /></div>
	{/if}
{/snippet}

{#snippet row(w: Worktree)}
	<li class="flex flex-wrap items-center">
		<!-- eslint-disable-next-line svelte/no-navigation-without-resolve -- review() resolves the route; only the query differs -->
		<a href={review(w)} class="flex h-[var(--ds-row-h)] min-w-0 flex-1 items-center gap-2.5 pl-6 pr-2 hover:bg-muted" data-testid="worktree">
			<span class="font-mono text-[12px] text-foreground">{w.branch || w.label}</span>
			<span class="min-w-0 truncate font-sans text-[12px] text-muted-foreground">{w.label}</span>
			{#if w.detached}<span class="font-sans text-[12px] text-muted-foreground">detached</span>{/if}
			{#if w.locked}<span class="font-sans text-[12px] text-muted-foreground">locked</span>{/if}
			<span class="ml-auto flex-none font-mono text-[12px] text-muted-foreground">
				{#if w.error}<span class="text-[var(--ds-danger)]">{w.error}</span>{:else}{w.summary}{w.summary && w.activityMs ? ' · ' : ''}{age(w.activityMs)}{/if}
			</span>
		</a>
		<button type="button" class="rounded-[var(--ds-radius)] px-1.5 font-sans text-[12px] text-muted-foreground hover:bg-muted hover:text-foreground disabled:opacity-45 mr-3" onclick={() => (starting = `worktree:${w.path}`)} aria-label="New session in {w.branch || w.label}">New session</button>
		{@render newSession(`worktree:${w.path}`, w.path)}
	</li>
{/snippet}

<div class="grid h-full min-h-0 grid-cols-[minmax(0,1fr)] grid-rows-[auto_minmax(0,1fr)]">
	<Toolbar title="Local" sub="{repos.length} {repos.length === 1 ? 'repository' : 'repositories'} · {sessions.list.length} {sessions.list.length === 1 ? 'session' : 'sessions'}">
		<form class="flex items-center gap-1.5" onsubmit={add}>
			<input class="{input} w-[260px]" placeholder="/path/to/a/checkout or ~/…" bind:value={folder} aria-label="Repository folder" />
			<button type="button" class={btn()} disabled={busy} onclick={pick}>Choose folder…</button>
			<button class={btn('primary')} disabled={busy || !folder.trim()}>Add</button>
		</form>
		<button type="button" class={btn()} disabled={busy || !repos.length} onclick={() => run(async () => (await local.refreshLocal({})).repos)}>Fetch and refresh</button>
	</Toolbar>

	<div class="grid min-h-0 grid-cols-[minmax(0,1fr)_1px_320px]">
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
							<h2 class="m-0 font-sans text-[13px] font-medium text-foreground">{r.name}</h2>
							<span class="min-w-0 truncate font-mono text-[12px] text-muted-foreground">{r.path}</span>
							<span class="ml-auto flex flex-none gap-0.5">
								<button type="button" class="rounded-[var(--ds-radius)] px-1.5 font-sans text-[12px] text-muted-foreground hover:bg-muted hover:text-foreground disabled:opacity-45" onclick={() => (starting = `issue:${r.path}`)} aria-label="New issue in {r.name}">New issue</button>
								<button type="button" class="rounded-[var(--ds-radius)] px-1.5 font-sans text-[12px] text-muted-foreground hover:bg-muted hover:text-foreground disabled:opacity-45" onclick={() => (starting = `repo:${r.path}`)} aria-label="New session in {r.name}">New session</button>
								<button type="button" class="rounded-[var(--ds-radius)] px-1.5 font-sans text-[12px] text-muted-foreground hover:bg-muted hover:text-foreground disabled:opacity-45" disabled={busy} onclick={() => run(() => local.removeRepo({ path: r.path }).then(() => {}))}>Remove</button>
							</span>
						</header>
						{@render newSession(`repo:${r.path}`, r.path)}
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
						{#if issuesIn(r.path).length}
							<h3 class="m-0 pb-1 pl-6 pt-3 font-mono text-[10px] font-medium uppercase tracking-[.07em] text-muted-foreground">Issues</h3>
							<ul class="m-0 list-none p-0" aria-label="Issues in {r.name}">
								{#each issuesIn(r.path) as i (i.id)}
									<li class="flex items-baseline gap-3 py-1.5 pl-6 pr-3 hover:bg-muted" data-testid="issue">
										<!-- eslint-disable-next-line svelte/no-navigation-without-resolve -- issueLink() resolves the route -->
										<a class="font-sans text-[13px] text-foreground hover:underline" href={issueLink(i)}>{i.title}</a>
										<span class="font-mono text-[11px] text-muted-foreground" data-testid="issue-type-state">{i.type}{#if i.state}&nbsp;· {i.state.replaceAll('_', ' ')}{/if}</span>
										<span class="font-sans text-[12px] text-muted-foreground">
											<!-- eslint-disable-next-line svelte/no-navigation-without-resolve -- Forgejo's page, outside Anvil -->
											{#if i.forgejoUrl}<a class="underline" href={i.forgejoUrl} target="_blank" rel="noreferrer">filed</a>{:else}{i.progress === 'approved' ? 'approved, not saved' : 'not filed'}{/if}
										</span>
										<span class="ml-auto font-mono text-[12px] text-muted-foreground">{new Date(Number(i.createdMs)).toLocaleDateString()}</span>
									</li>
								{/each}
							</ul>
						{/if}
						{#if goalsIn(r.path).length}
							<h3 class="m-0 pb-1 pl-6 pt-3 font-mono text-[10px] font-medium uppercase tracking-[.07em] text-muted-foreground">Goals</h3>
							<div class="pl-4"><GoalList goals={goalsIn(r.path)} label="Goals in {r.name}" /></div>
						{/if}
					</section>
				{/each}
			</div>
		</div>
		<div class="bg-border"></div>
		<TerminalList />
	</div>
</div>
