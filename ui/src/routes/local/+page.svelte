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
	import { field, ghost, primary, secondary } from '#lib/ui.ts';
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
		<div class="my-2 basis-full rounded-md border p-3"><NewTerminal cwd={path} onstarted={opened} oncancel={() => (starting = '')} /></div>
	{/if}
{/snippet}

{#snippet row(w: Worktree)}
	<li class="flex flex-wrap items-center gap-1">
		<!-- eslint-disable-next-line svelte/no-navigation-without-resolve -- review() resolves the route; only the query differs -->
		<a href={review(w)} class="flex flex-1 items-baseline gap-3 rounded-md px-2 py-1.5 hover:bg-accent" data-testid="worktree">
			<span class="font-medium">{w.branch || w.label}</span>
			<span class="text-[length:var(--type-caption)] text-muted-foreground">{w.label}</span>
			{#if w.detached}<span class="text-[length:var(--type-caption)] text-muted-foreground">detached</span>{/if}
			{#if w.locked}<span class="text-[length:var(--type-caption)] text-muted-foreground">locked</span>{/if}
			<span class="ml-auto text-[length:var(--type-caption)] text-muted-foreground">
				{#if w.error}<span class="text-destructive">{w.error}</span>{:else}{w.summary}{w.summary && w.activityMs ? ' · ' : ''}{age(w.activityMs)}{/if}
			</span>
		</a>
		<button type="button" class={ghost} onclick={() => (starting = `worktree:${w.path}`)} aria-label="New session in {w.branch || w.label}">New session</button>
		{@render newSession(`worktree:${w.path}`, w.path)}
	</li>
{/snippet}

<div class="flex flex-col gap-6">
	<div class="flex items-center gap-3">
		<h1 class="mr-auto text-xl font-semibold">Local repositories</h1>
		<button type="button" class={secondary} disabled={busy || !repos.length} onclick={() => run(async () => (await local.refreshLocal({})).repos)}
			>Fetch and refresh</button
		>
	</div>

	<form class="flex items-end gap-2" onsubmit={add}>
		<label class="flex flex-1 flex-col gap-1">
			<span class="text-[length:var(--type-control)] font-medium">Add a repository</span>
			<input class={field} placeholder="/path/to/a/checkout or ~/…" bind:value={folder} aria-label="Repository folder" />
		</label>
		<button type="button" class={secondary} disabled={busy} onclick={pick}>Choose folder…</button>
		<button class={primary} disabled={busy || !folder.trim()}>Add</button>
	</form>

	<TerminalList />

	{#if error}<p role="alert" class="text-destructive">{error}</p>{/if}
	{#if loading}
		<p class="text-muted-foreground" role="status">Reading repositories…</p>
	{:else if !repos.length}
		<p class="text-muted-foreground">No repositories yet. Add a checkout's folder to review its branches and uncommitted work without Forgejo.</p>
	{/if}

	{#each repos as r (r.path)}
		<section class="rounded-md border bg-card p-3" aria-label={r.name}>
			<header class="mb-2 flex items-baseline gap-2">
				<h2 class="font-semibold">{r.name}</h2>
				<span class="text-[length:var(--type-caption)] text-muted-foreground">{r.path}</span>
				<button type="button" class="{ghost} ml-auto" onclick={() => (starting = `issue:${r.path}`)} aria-label="New issue in {r.name}">New issue</button>
				<button type="button" class={ghost} onclick={() => (starting = `repo:${r.path}`)} aria-label="New session in {r.name}">New session</button>
				<button type="button" class={ghost} disabled={busy} onclick={() => run(() => local.removeRepo({ path: r.path }).then(() => {}))}>Remove</button>
			</header>
			{@render newSession(`repo:${r.path}`, r.path)}
			{#if starting === `issue:${r.path}`}
				<div class="my-2 rounded-md border p-3"><NewIssue cwd={r.path} onstarted={opened} oncancel={() => (starting = '')} /></div>
			{/if}
			{#if r.error}<p role="alert" class="text-destructive">{r.error}</p>{/if}
			{#if r.fetchError}<p class="text-[length:var(--type-caption)] text-amber-600 dark:text-amber-400">Fetch failed: {r.fetchError}</p>{/if}
			<ul>
				{#each r.worktrees as w (w.path)}{@render row(w)}{/each}
			</ul>
			{#if r.more.length}
				<details>
					<summary class="cursor-pointer px-2 py-1 text-[length:var(--type-caption)] text-muted-foreground">{r.more.length} more</summary>
					<ul>
						{#each r.more as w (w.path)}{@render row(w)}{/each}
					</ul>
				</details>
			{/if}
			{#if issuesIn(r.path).length}
				<h3 class="mt-2 px-2 text-[length:var(--type-caption)] font-medium text-muted-foreground">Issues</h3>
				<ul aria-label="Issues in {r.name}">
					{#each issuesIn(r.path) as i (i.id)}
						<li class="flex items-baseline gap-3 rounded-md px-2 py-1.5 hover:bg-accent" data-testid="issue">
							<!-- eslint-disable-next-line svelte/no-navigation-without-resolve -- issueLink() resolves the route -->
							<a class="font-medium hover:underline" href={issueLink(i)}>{i.title}</a>
							<span class="text-[length:var(--type-caption)] text-muted-foreground">
								<!-- eslint-disable-next-line svelte/no-navigation-without-resolve -- Forgejo's page, outside Anvil -->
								{#if i.forgejoUrl}<a class="underline" href={i.forgejoUrl} target="_blank" rel="noreferrer">filed</a>{:else}{i.progress === 'approved' ? 'approved, not saved' : 'not filed'}{/if}
							</span>
							<span class="ml-auto text-[length:var(--type-caption)] text-muted-foreground">{new Date(Number(i.createdMs)).toLocaleDateString()}</span>
						</li>
					{/each}
				</ul>
			{/if}
			{#if goalsIn(r.path).length}
				<h3 class="mt-2 px-2 text-[length:var(--type-caption)] font-medium text-muted-foreground">Goals</h3>
				<GoalList goals={goalsIn(r.path)} label="Goals in {r.name}" />
			{/if}
		</section>
	{/each}
</div>
