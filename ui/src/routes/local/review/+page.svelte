<!--
	A local review (G14, the donor's LocalWorkspace): one worktree read like a PR, through the same Changes, Commits and
	Guide tabs, with what it compares chosen in the header (six modes, as Plannotator offers them); its sessions are in
	the terminal dock beside it. Files that change on disk are announced, never re-rendered under the reader.
-->
<script lang="ts">
	import { Banner, PRTabs, SelectField, Spinner, toolbar, toolbarSpacer, toolbarTitle } from '@anvil/design-system';
	import { onMount, untrack } from 'svelte';
	import { SvelteURLSearchParams } from 'svelte/reactivity';
	import { page } from '$app/state';
	import { goto } from '$app/navigation';
	import { resolve } from '$app/paths';
	import { ConnectError } from '@connectrpc/connect';
	import { local, pr } from '#lib/api.ts';
	import ChangesTab from '#lib/ChangesTab.svelte';
	import DiffSkeleton from '#lib/DiffSkeleton.svelte';
	import CommitsTab from '#lib/CommitsTab.svelte';
	import GuideTab from '#lib/GuideTab.svelte';
	import { loadThreads } from '#lib/comments.svelte.ts';
	import { openTab, retitleTab } from '#lib/tabs.svelte.ts';
	import { folderName } from '#lib/terminals.svelte.ts';
	import ReviewTab from '#lib/ReviewTab.svelte';
	import WorkbenchPane from '#lib/WorkbenchPane.svelte';
	import { resetReview, type Place, type PrRef } from '#lib/review.svelte.ts';
	import type { GetPrResponse } from '../../../client/anvil/v1/pr_pb.ts';
	import type { GetBasesResponse } from '../../../client/anvil/v1/local_pb.ts';

	const q = $derived(page.url.searchParams);
	/** Bumped by Refresh: the same review read again. */
	let version = $state(0);
	const key = $derived(JSON.stringify([q.get('path') ?? '', q.get('mode') ?? 'all', q.get('base') ?? '', version]));
	const prRef = $derived.by((): PrRef => {
		const [path, mode, base] = JSON.parse(key) as string[];
		return { owner: '', repo: '', index: 0, local: { path, mode, base } };
	});
	const workspace = $derived(prRef.local!);

	// The tab strip holds this review: one tab per folder, opened on arrival and kept at the address last shown (its
	// compare mode, base and tab), then named "branch · folder" once loaded. Naming never reopens a closed tab.
	// The address the tab returns to. The terminal page's Collapse adds `terminal`, a one-off: kept, it would reopen
	// a panel closed since.
	const tabQuery = $derived.by(() => {
		const params = new SvelteURLSearchParams(page.url.search);
		params.delete('terminal');
		return params.toString();
	});
	$effect(() => {
		const path = workspace.path;
		const query = tabQuery;
		// A visit opens a preview; another view of it (mode, base, sub-tab) keeps it (tabs.ts, `opened`).
		if (path) untrack(() => openTab({ path, query, title: '', preview: true }));
	});
	$effect(() => {
		// Only this folder's detail names it: on a switch the last folder's is still held until the load clears it.
		const branch = loadedPath === workspace.path ? (detail?.pr?.headBranch ?? '') : '';
		untrack(() => retitleTab({ path: workspace.path, query: tabQuery, title: branch ? `${branch} · ${folderName(workspace.path)}` : '' }));
	});

	let detail = $state<GetPrResponse>();
	/** The folder `detail` was read from. */
	let loadedPath = $state('');
	let bases = $state<GetBasesResponse>();
	let error = $state('');
	let moved = $state(false);
	let commitCount = $state(0);
	let changes = $state<{ jump: (path: string, row?: Place) => Promise<void>; reset: () => void }>();
	/** The state on disk the review was read at, and the latest one seen. */
	let readAt = $state('');
	let seen = $state('');

	$effect(() => {
		const ref = prRef;
		let current = true;
		detail = undefined;
		error = '';
		moved = false;
		resetReview();
		// This review's drafts (G14b); the last PR's threads and composer go with it.
		untrack(() => void loadThreads(ref));
		untrack(() => changes?.reset());
		local
			.getFingerprint({ local: ref.local })
			.then((f) => current && (readAt = seen = f.fingerprint))
			.catch(() => {});
		pr.getPr({ pr: ref })
			.then((r) => {
				if (!current) return;
				detail = r;
				loadedPath = ref.local?.path ?? '';
				pr.getMoves({ pr: ref })
					.then((m) => current && (moved = m.paths.length > 0))
					.catch(() => {});
			})
			.catch((e) => current && (error = ConnectError.from(e).rawMessage));
		local
			.getBases({ local: ref.local })
			.then((b) => current && (bases = b))
			.catch(() => {});
		return () => (current = false);
	});

	/** Checks the disk every minute and when the window comes back, as the donor did; a change shows a notice. */
	function check() {
		local
			.getFingerprint({ local: workspace })
			.then((f) => (seen = f.fingerprint))
			.catch(() => {});
	}
	onMount(() => {
		const every = setInterval(check, 60_000);
		addEventListener('focus', check);
		return () => {
			clearInterval(every);
			removeEventListener('focus', check);
		};
	});
	const changedOnDisk = $derived(!!readAt && !!seen && seen !== readAt);

	// Changes is the default (the reader, 2026-12-13; it was the Workbench, goal port-chase fact 1): no `tab`, or one
	// this page doesn't know.
	const tab = $derived.by(() => {
		const t = q.get('tab');
		return t === 'workbench' || t === 'commits' || t === 'guide' || t === 'review' ? t : 'changes';
	});
	/** The workbench mounts on first view and then stays, hidden: leaving the sub-tab must not reload it. */
	let workbenchShown = $state(false);
	$effect(() => {
		if (tab === 'workbench') workbenchShown = true;
	});
	const commit = $derived(q.get('commit') ?? '');
	function href(change: Record<string, string>) {
		// eslint-disable-next-line svelte/prefer-svelte-reactivity -- a one-off copy to build a link, never reactive
		const next = new URLSearchParams(q.toString());
		for (const [k, v] of Object.entries(change)) {
			if (v) next.set(k, v);
			else next.delete(k);
		}
		return `${resolve('/local/review')}?${next}`;
	}
	// eslint-disable-next-line svelte/no-navigation-without-resolve -- href() resolves the route; only the query differs
	const go = (change: Record<string, string>) => goto(href(change), { reset: false });
	/** A finding from the Review tab: Changes, at its lines. */
	async function findingAt(path: string, start: number, end: number) {
		await go({ tab: 'changes' });
		await changes?.jump(path, { side: 'after', line: start, end });
	}

	const mode = $derived(bases?.modes.find((m) => m.id === workspace.mode) ?? bases?.modes[0]);
	const p = $derived(detail?.pr);
	const files = $derived(detail?.files ?? []);


	// What the Guide and Review tabs show beside their names: a dot while writing or written, the findings' count.
	let guideMark = $state<{ dot?: 'ready' | 'running' }>({});
	let reviewMark = $state<{ dot?: 'running'; count?: number }>({});
	/** The bases to compare against: the default branch, then branches and recent commits, and an unlisted one in the URL. */
	const baseOptions = $derived([
		{ value: '', label: `${bases?.defaultBranch || 'default branch'} (default)` },
		...(bases?.branches ?? []).map((b) => ({ value: b, label: b, group: 'Branches' })),
		...(bases?.commits ?? []).map((c) => ({ value: c.sha, label: `${c.sha.slice(0, 7)} ${c.subject}`, group: 'Commits' })),
		...(workspace.base && !bases?.branches.includes(workspace.base) && !bases?.commits.some((c) => c.sha === workspace.base) ? [{ value: workspace.base, label: workspace.base }] : [])
	]);
</script>

<svelte:head><title>{p?.title ?? 'Local review'} · Anvil</title></svelte:head>

<div class="grid h-full min-h-0 grid-cols-[minmax(0,1fr)]">
	<div class="flex min-h-0 min-w-0 flex-col">
		<div class={toolbar}>
			<h1 class={toolbarTitle} data-testid="local-title">{p?.title ?? bases?.subject ?? 'Local review'}</h1>
			<span class={toolbarSpacer}></span>
			<div class="flex items-center gap-2 font-sans text-[12px]">
				<span class="text-muted-foreground">Compare</span>
				<SelectField
					compact
					ariaLabel="Compare mode"
					value={workspace.mode}
					options={(bases?.modes ?? []).map((m) => ({ value: m.id, label: m.label, title: m.description }))}
					onchange={(v: string) => go({ mode: v, commit: '' })}
				/>
			</div>
			{#if mode?.usesBase}
				<div class="flex max-w-64 items-center gap-2 font-sans text-[12px]">
					<span class="text-muted-foreground">against</span>
					<SelectField compact ariaLabel="Base" value={workspace.base} options={baseOptions} onchange={(v: string) => go({ base: v, commit: '' })} />
				</div>
			{/if}
		</div>
		<p class="m-0 truncate border-b border-[var(--ds-line)] px-4 py-1.5 font-mono text-[12px] text-muted-foreground">
			{workspace.path}{#if mode} · {mode.description}{/if}
		</p>

		{#if changedOnDisk}
			<Banner tone="warn" icon="alert">
				Files changed on disk.
				<button type="button" class="underline underline-offset-3" onclick={() => version++}>Refresh</button>
			</Banner>
		{/if}

		{#if error}
			<Banner tone="danger" icon="alert">{error}</Banner>
		{:else}
			{#if detail?.diffWarning}
				<Banner tone="warn" icon="alert">{detail.diffWarning}</Banner>
			{/if}
			<!-- A tab switch keeps the scroll and the focus (SvelteKit's `reset`, read from ancestors). -->
			<div data-sveltekit-reset="false">
				<PRTabs
					label="Local review"
					value={tab}
					items={[
						{ id: 'changes', label: 'Changes', count: files.length, href: href({ tab: '' }) },
						{ id: 'commits', label: 'Commits', count: commitCount || '', href: href({ tab: 'commits' }) },
						{ id: 'guide', label: 'Guide', href: href({ tab: 'guide' }), ...guideMark },
						{ id: 'review', label: 'Review', href: href({ tab: 'review' }), ...reviewMark },
						{ id: 'workbench', label: 'Workbench', href: href({ tab: 'workbench' }) }
					]}
				/>
			</div>

			{#if workbenchShown && workspace.path}
				<div class={tab === 'workbench' ? 'flex min-h-0 flex-1 flex-col' : 'hidden'}>
					<WorkbenchPane folder={workspace.path} />
				</div>
			{/if}
			<!-- Changes fills the column with its own panes; the other tabs keep their margin. -->
			<div class={tab === 'changes' ? 'flex min-h-0 flex-1 flex-col' : 'hidden'}>
				{#if !p}
					<DiffSkeleton label="Reading the checkout" />
				{:else if files.length}
					<ChangesTab bind:this={changes} {prRef} {files} additions={p.additions} deletions={p.deletions} {moved} active={tab === 'changes'} />
				{:else}
					<p class="px-6 pt-4 text-muted-foreground">Nothing to compare: {mode?.label ?? 'this mode'} has no changes.</p>
				{/if}
			</div>
			<!-- The other tabs read the checkout too: they wait for it. -->
			{#if !p}
				{#if tab !== 'changes' && tab !== 'workbench'}<p class="flex items-center gap-2 px-6 pt-4 text-muted-foreground" role="status"><Spinner label="Reading the checkout" />Reading the checkout…</p>{/if}
			{:else}
				<div class={tab === 'commits' ? 'flex min-h-0 flex-1 flex-col px-6 pt-4' : 'hidden'}>
					<CommitsTab {prRef} bind:count={commitCount} updatedAt={readAt} selected={commit} open={tab === 'commits'} onselect={(sha: string) => go({ tab: 'commits', commit: sha })} />
				</div>
				<div class={tab === 'guide' ? 'flex min-h-0 flex-1 flex-col' : 'hidden'}>
					<GuideTab bind:mark={guideMark} {prRef} {files} />
				</div>
				<div class={tab === 'review' ? 'flex min-h-0 flex-1 flex-col px-3 pt-3' : 'hidden'}>
					<ReviewTab bind:mark={reviewMark} {prRef} open={tab === 'review'} onjump={findingAt} />
				</div>
			{/if}
		{/if}
	</div>
</div>
