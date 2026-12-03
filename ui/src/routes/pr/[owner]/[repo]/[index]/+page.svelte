<script lang="ts">
	// The donor's PR page (components/PrSummary.tsx) with its Summary (PrFeedbackView.tsx), Changes
	// (PrChangesView.tsx), Commits (PrCommitsView.tsx) and Checks (PrChecksView.tsx) tabs; a PR opens on Summary, as the donor's. Other tabs come with later groups. Opening the
	// page marks the PR read.
	import { page } from '$app/state';
	import { goto } from '$app/navigation';
	import { resolve } from '$app/paths';
	import SummaryTab from '#lib/SummaryTab.svelte';
	import PrSidebar from '#lib/PrSidebar.svelte';
	import CommitsTab from '#lib/CommitsTab.svelte';
	import ChecksTab from '#lib/ChecksTab.svelte';
	import GuideTab from '#lib/GuideTab.svelte';
	import { ConnectError } from '@connectrpc/connect';
	import { pr } from '#lib/api.ts';
	import { toggleQuiet } from '#lib/diff.svelte.ts';
	import DiffLayoutBar from '#lib/DiffLayoutBar.svelte';
	import { field, tones } from '#lib/ui.ts';
	import ChangesDiff from '#lib/ChangesDiff.svelte';
	import DiffFileHeader from '#lib/DiffFileHeader.svelte';
	import FileTree from '#lib/FileTree.svelte';
	import { markSection } from '#lib/here.ts';
	import ReviewBar from '#lib/ReviewBar.svelte';
	import ThreadView from '#lib/ThreadView.svelte';
	import { comments, loadThreads, outdatedThreads } from '#lib/comments.svelte.ts';
	import type { ReviewThread } from '../../../../../client/anvil/v1/pr_pb.ts';
	import { failedTicks, fileViewed, folded, resetReview, tick, unfold, type Place } from '#lib/review.svelte.ts';
	import { tick as rendered, untrack } from 'svelte';
	import type { GetPrResponse } from '../../../../../client/anvil/v1/pr_pb.ts';

	// Keyed by a string, so a tab switch (same PR, new query) keeps the same object and nothing reloads.
	const prKey = $derived(JSON.stringify([page.params.owner ?? '', page.params.repo ?? '', page.params.index ?? '']));
	const prRef = $derived.by(() => {
		const [owner, repo, index] = JSON.parse(prKey) as string[];
		return { owner, repo, index: Number(index) };
	});
	let detail = $state<GetPrResponse>();
	let error = $state('');
	let filter = $state('');
	/** The PR's moves are matched (`GetMoves` answered): each file asks again for its notes. */
	let moved = $state(false);
	/** The Commits tab's count, once it has listed them. */
	let commitCount = $state(0);

	$effect(() => {
		const ref = prRef;
		let current = true;
		detail = undefined;
		error = '';
		moved = false;
		resetReview();
		// Untracked: it reads and writes the comments store, which would run this effect again.
		untrack(() => void loadThreads(ref));
		cursor = undefined;
		stack = [];
		pr.getPr({ pr: ref })
			.then((r) => {
				if (!current) return;
				detail = r;
				// Matching reads the PR's files on the server; the diffs show meanwhile, and the notes come after.
				pr.getMoves({ pr: ref })
					.then((m) => current && (moved = m.paths.length > 0))
					.catch(() => {});
			})
			.catch((e) => current && (error = ConnectError.from(e).rawMessage));
		return () => (current = false);
	});

	/** After an action: the PR again (state, title, update time), keeping what the page shows. */
	function reload() {
		const ref = prRef;
		pr.getPr({ pr: ref })
			.then((r) => ref === prRef && (detail = r))
			.catch(() => {});
	}

	/** The tab, in the URL (`?tab=changes`) so a reload or a link keeps it. Changes stays mounted while hidden, so its
	 * diffs and scroll survive a switch, as the donor keeps visited tabs. */
	const tab = $derived.by(() => {
		const t = page.url.searchParams.get('tab');
		return t === 'changes' || t === 'commits' || t === 'checks' || t === 'guide' ? t : 'summary';
	});
	/** The open commit (`?commit=`), so a reload or a link keeps it; empty: the newest. */
	const commit = $derived(page.url.searchParams.get('commit') ?? '');
	/** The open check (`?job=`), as `job:<id>` or `status:<id>`; empty: the first listed. */
	const job = $derived(page.url.searchParams.get('job') ?? '');
	/** The tab's link; `at` is its open commit (Commits) or check (Checks). */
	const tabHref = (t: string, at = '') =>
		`${resolve('/pr/[owner]/[repo]/[index]', { owner: prRef.owner, repo: prRef.repo, index: String(prRef.index) })}?tab=${t}${at ? `&${t === 'checks' ? 'job' : 'commit'}=${encodeURIComponent(at)}` : ''}`;
	// eslint-disable-next-line svelte/no-navigation-without-resolve -- tabHref resolves the route; only the query differs
	const show = (t: string, at = '') => goto(tabHref(t, at), { reset: false });

	const p = $derived(detail?.pr);
	const files = $derived(detail?.files ?? []);
	const shown = $derived(files.filter((f) => f.path.toLowerCase().includes(filter.trim().toLowerCase())));
	const prState = $derived(p ? (p.merged ? 'merged' : p.isDraft && p.state === 'open' ? 'draft' : p.state) : '');
	const stateTone: Record<string, string> = {
		open: 'bg-emerald-600 text-white',
		draft: 'bg-muted text-muted-foreground',
		merged: 'bg-violet-600 text-white',
		closed: 'bg-destructive text-white'
	};
	const anchor = (path: string) => `file-${encodeURIComponent(path)}`;

	// Review keys walk files, in the order they show: `v` marks the file being read Viewed (it folds) and goes to the
	// next unviewed one. Symbols are for finding your way (the tree and the outline jump to them); they are not ticked.
	let cursor = $state<string>();
	/** The diffs' own scroll box: what "the top of the screen" means for the file being read. */
	let scroller = $state<HTMLElement>();
	let stack: string[] = [];
	const done = (path: string) => fileViewed(path, files.find((f) => f.path === path)?.viewed);
	const mark = (path: string, viewed: boolean) => tick(prRef, [path], [], viewed);

	/** Goes to a file, or to one of its symbols (a folded file opens first), and marks the place. */
	async function jump(path: string, row?: Place) {
		cursor = path;
		if (row && folded(path, files.find((f) => f.path === path)?.viewed)) {
			unfold(path);
			await rendered();
		}
		const section = document.getElementById(anchor(path));
		if (!section) return;
		// shortcut: a removed symbol (old side) or one inside a hidden gap scrolls to its file; revealing it comes later.
		if (row && row.side === 'after' && markSection(section, row.line, Math.max(row.line, row.end))) return;
		section.scrollIntoView({ block: 'start' });
	}

	/** The file being read: the last one gone to, else the one at the top of the screen. */
	function current(all: string[]): number {
		const at = cursor ? all.indexOf(cursor) : -1;
		if (at >= 0) return at;
		const edge = (scroller?.getBoundingClientRect().top ?? 0) + 40;
		const top = all.findIndex((path) => (document.getElementById(anchor(path))?.getBoundingClientRect().bottom ?? 0) > edge);
		return Math.max(top, 0);
	}

	/** The next unviewed file from `from`, in `dir`, wrapping; none when every file is viewed. */
	function unviewed(all: string[], from: number, dir: 1 | -1): string | undefined {
		for (let i = 1; i <= all.length; i++) {
			const path = all[(from + dir * i + all.length * i) % all.length];
			if (!done(path)) return path;
		}
	}

	/** A thread from Summary or the outdated list: Changes, at its line; one whose line left the diff, in that list. */
	async function openThread(t: ReviewThread) {
		await show('changes');
		if (t.outdated) comments.showOutdated = true;
		else await jump(t.path, { side: t.side, line: t.line, end: t.line });
	}

	function onkeydown(e: KeyboardEvent) {
		const target = e.target as HTMLElement | null;
		if (tab !== 'changes') return;
		if (e.ctrlKey || e.metaKey || e.altKey || target?.closest('input, textarea, select, [contenteditable]')) return;
		const all = shown.map((f) => f.path);
		if (!all.length) return;
		const at = current(all);
		const go = (path: string | undefined) => void (path && jump(path));
		if (e.key === 'v') {
			// Mark the file being read Viewed and go to the next unviewed one; on a viewed file, untick it and stay.
			const path = all[at];
			if (done(path)) mark(path, false);
			else {
				mark(path, true);
				stack.push(path);
				go(unviewed(all, at, 1));
			}
		} else if (e.key === 'V') {
			const path = stack.pop();
			if (path) {
				mark(path, false);
				go(path);
			}
		} else if (e.key === 'n') go(unviewed(all, at, 1));
		else if (e.key === 'N') go(unviewed(all, at, -1));
		else if (e.key === 'w') toggleQuiet();
		else return;
		e.preventDefault();
	}

</script>

<svelte:window {onkeydown} />

<svelte:head><title>{p ? `${p.title} · #${p.number}` : 'Pull request'} · Anvil</title></svelte:head>

{#if error}
	<p class="rounded-md border border-destructive/40 bg-destructive/10 px-3 py-2 text-destructive" role="alert">{error}</p>
{:else if !p}
	<p class="text-muted-foreground" role="status">Loading pull request…</p>
{:else}
	<header class="mb-4 shrink-0">
		<h1 class="text-xl font-semibold tracking-tight">{p.title}</h1>
		<div class="mt-1 flex flex-wrap items-center gap-x-2 gap-y-1 text-[length:var(--type-control)] text-muted-foreground">
			<span class="rounded-full px-2 py-0.5 text-[length:var(--type-caption)] font-medium {stateTone[prState] ?? ''}" data-testid="pr-state"
				>{prState}</span
			>
			<span>{p.repo} #{p.number}</span>
			<span>by {p.author}</span>
			<span>updated {new Date(p.updatedAt).toLocaleString()}</span>
			<!-- eslint-disable-next-line svelte/no-navigation-without-resolve -- the PR on Forgejo, not an app route -->
			<a href={p.url} target="_blank" rel="noreferrer" class="ml-auto hover:text-foreground hover:underline">Open in Forgejo ↗</a>
		</div>
		{#if detail?.baseCi}
			{@const ci = detail.baseCi}
			<p class="mt-2 text-[length:var(--type-control)] {ci.state === 'failure' ? tones.danger : tones.warning}" data-testid="base-ci" role="status">
				{#if ci.state === 'failure'}
					{ci.branch}'s CI is failing {ci.headIsMerge ? 'since this merged' : 'after later commits'}{#if ci.failingUrl}
						·
						<!-- eslint-disable-next-line svelte/no-navigation-without-resolve -- the failing job on Forgejo, not an app route -->
						<a href={ci.failingUrl} target="_blank" rel="noreferrer" class="underline underline-offset-3">Open the failing job ↗</a>{/if}
				{:else}
					{ci.branch}'s CI is running…
				{/if}
			</p>
		{/if}
	</header>

	{#if detail?.diffWarning}
		<p class="mb-3 shrink-0 rounded-md border border-amber-500/40 bg-amber-500/10 px-3 py-2 text-amber-700 dark:text-amber-400" role="status">
			{detail.diffWarning}
		</p>
	{/if}

	<nav class="mb-3 flex shrink-0 items-center gap-4 border-b" aria-label="Pull request">
		{#each [{ id: 'summary', label: 'Summary', count: '' }, { id: 'changes', label: 'Changes', count: String(files.length) }, { id: 'commits', label: 'Commits', count: commitCount ? String(commitCount) : '' }, { id: 'checks', label: 'Checks', count: '' }, { id: 'guide', label: 'Guide', count: '' }] as t (t.id)}
			<!-- eslint-disable-next-line svelte/no-navigation-without-resolve -- tabHref resolves the route; only the query differs -->
			<a href={tabHref(t.id, t.id === 'commits' ? commit : t.id === 'checks' ? job : '')}
				data-sveltekit-noscroll
				data-sveltekit-keepfocus
				class="-mb-px border-b-2 pb-2 text-[length:var(--type-control)] {tab === t.id
					? 'border-primary font-medium'
					: 'border-transparent text-muted-foreground hover:text-foreground'}"
				aria-current={tab === t.id ? 'page' : undefined}
				>{t.label}
				{#if t.count}<span class="text-muted-foreground">{t.count}</span>{/if}</a
			>
		{/each}
	</nav>

	<div class={tab === 'summary' ? 'flex min-h-0 flex-1 gap-6' : 'hidden'}>
		<div class="flex min-w-0 flex-1 flex-col">
			<SummaryTab {prRef} updatedAt={p.updatedAt} onchanges={() => show('changes')} onthread={openThread} />
		</div>
		<PrSidebar {prRef} headSha={p.headSha} updatedAt={p.updatedAt} onchanged={reload} />
	</div>

	<div class={tab === 'commits' ? 'flex min-h-0 flex-1 flex-col' : 'hidden'}>
		<CommitsTab {prRef} bind:count={commitCount} updatedAt={p.updatedAt} selected={commit} open={tab === 'commits'} onselect={(sha: string) => show('commits', sha)} />
	</div>

	<div class={tab === 'checks' ? 'flex min-h-0 flex-1 flex-col' : 'hidden'}>
		<ChecksTab {prRef} updatedAt={p.updatedAt} selected={job} open={tab === 'checks'} onselect={(id: string) => show('checks', id)} />
	</div>

	<div class={tab === 'guide' ? 'flex min-h-0 flex-1 flex-col' : 'hidden'}>
		<GuideTab {prRef} {files} open={tab === 'guide'} />
	</div>

	<div class={tab === 'changes' ? 'flex min-h-0 flex-1 flex-col' : 'hidden'}>

	<div class="mb-3 flex shrink-0 items-center gap-2">
		<span class="text-[length:var(--type-caption)] text-muted-foreground"
			>{files.length} {files.length === 1 ? 'file' : 'files'} · <span class="text-[color:var(--code-added)]"
				>+{p.additions}</span
			>
			<span class="text-[color:var(--code-deleted)]">−{p.deletions}</span></span
		>
		<div class="ml-auto flex items-center gap-2"><ReviewBar /><DiffLayoutBar /></div>
	</div>
	{#if comments.showOutdated && outdatedThreads().length}
		<div class="mb-3 flex max-h-[40vh] shrink-0 flex-col gap-2 overflow-y-auto" data-testid="outdated-threads">
			{#each outdatedThreads() as t (t.id)}<ThreadView thread={t} onopen={() => openThread({ ...t, outdated: false })} />{/each}
		</div>
	{/if}

	<!-- Below the pinned header, the tree and the diffs scroll apart. -->
	<div class="grid min-h-0 flex-1 grid-cols-[16rem_minmax(0,1fr)] gap-4">
		<aside class="flex min-h-0 flex-col gap-2 pb-4" aria-label="Files">
			<input class={field} type="search" placeholder="Find a file" aria-label="Find a file" bind:value={filter} />
			{#if shown.length}
				<FileTree {prRef} files={shown} onjump={jump} />
			{:else}
				<p class="px-2 py-1 text-[length:var(--type-caption)] text-muted-foreground">No files match.</p>
			{/if}
			{#each failedTicks() as t (t.id + t.path)}
				<p role="alert" class="text-[length:var(--type-caption)] text-destructive">Viewed not saved: {t.error}</p>
			{/each}
		</aside>
		<div class="flex min-w-0 flex-col gap-4 overflow-y-auto pb-4" bind:this={scroller} data-testid="diff-scroller">
			{#each shown as f (f.path)}
				<section id={anchor(f.path)} class="scroll-mt-4 overflow-clip rounded-md border border-black/40" aria-label={f.path}>
					<DiffFileHeader {prRef} file={f} />
					{#if !folded(f.path, f.viewed)}
						<ChangesDiff {prRef} file={f} moves={moved} onjump={jump} />
					{/if}
				</section>
			{/each}
		</div>
	</div>
	</div>
{/if}
