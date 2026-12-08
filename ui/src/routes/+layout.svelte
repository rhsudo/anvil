<script lang="ts">
	import '../app.css';
	import { onMount } from 'svelte';
	import { page } from '$app/state';
	import { goto } from '$app/navigation';
	import { resolve } from '$app/paths';
	import { AppShell, Banner, Brand, Sidebar, StatusBar, TabStrip, type NavGroupData, type NavItemData, type StatusItemData } from '@anvil/design-system';
	import favicon from '#lib/assets/favicon.svg';
	import { folderName, sessionName, sessions, watchTerminals } from '#lib/terminals.svelte.ts';
	import { proposals } from '#lib/issues.svelte.ts';
	import { modelQueue, watchModelQueue } from '#lib/modelQueue.svelte.ts';
	import { pollHealth, server } from '#lib/health.svelte.ts';
	import { closeTab, tabs as openPrs } from '#lib/tabs.svelte.ts';
	import { tabKey, type OpenTab } from '#lib/tabs.ts';
	import { prParams } from '#lib/links.ts';
	import { queueTarget } from '#lib/queueLinks.ts';
	import type { QueueCall } from '../client/anvil/v1/agent_pb.ts';
	import { inTauri, openExternal } from '#lib/ipc.ts';
	import { listen } from '@tauri-apps/api/event';
	import RepoPanel from '#lib/RepoPanel.svelte';
	import { local } from '#lib/api.ts';
	import type { LayoutProps } from './$types';

	let { children }: LayoutProps = $props();

	// Terminal sessions, the model queue (the status bar's streams) and the server's health (the failed banner,
	// polled: a stream here would hold one of the browser's six connections on every page).
	onMount(() => {
		const abort = new AbortController();
		void watchTerminals(abort.signal);
		void watchModelQueue(abort.signal);
		void pollHealth(abort.signal);
		// The app's menu bar (app/src-tauri/src/main.rs): ⌘W and ⌘, arrive here even when nothing has focus.
		const unlisten = inTauri() ? listen<string>('menu', (event) => menu(event.payload)) : undefined;
		return () => {
			abort.abort();
			void unlisten?.then((off) => off());
		};
	});
	function menu(id: string) {
		if (id === 'close-tab' && showing) close(showing);
		else if (id === 'settings') void goto(resolve('/'));
	}


	const groups: NavGroupData[] = [
		{
			caption: 'Review',
			items: [
				{ id: resolve('/overview'), label: 'Overview', icon: 'overview', href: resolve('/overview') },
				{ id: resolve('/queue'), label: 'Queue', icon: 'queue', href: resolve('/queue') }
			]
		},
		{
			caption: 'Work',
			items: [
				{ id: resolve('/local'), label: 'Local', icon: 'folder', href: resolve('/local') },
				{ id: resolve('/goals'), label: 'Goals', icon: 'target', href: resolve('/goals') },
				{ id: resolve('/chat'), label: 'Chat', icon: 'chat', href: resolve('/chat') }
			]
		}
	];
	const pinned: NavItemData[] = [{ id: resolve('/'), label: 'Settings', icon: 'settings', href: resolve('/') }];

	// The repository's session beside every page: the repository this page is about (a review's folder, an issue, a goal,
	// a PR's repository), else the last one. Its own session page shows the session at full width, so no panel there.
	const PANEL = 'anvil.repoPanel.open';
	let panelOpen = $state(globalThis.localStorage?.getItem(PANEL) === '1');
	function setPanel(open: boolean) {
		panelOpen = open;
		localStorage.setItem(PANEL, open ? '1' : '0');
	}
	let repoPath = $state('');
	let unadded = $state('');
	let repos = $state<string[]>([]);
	const about = $derived.by((): Record<string, string> | null => {
		const q = page.url.searchParams;
		switch (page.route.id) {
			case '/local/review':
				return { path: q.get('path') ?? '' };
			case '/local/issue':
				return { issueId: q.get('id') ?? '' };
			case '/local/goal':
				return { goalId: q.get('id') ?? '' };
			case '/pr/[owner]/[repo]/[index]':
				return { repo: `${page.params.owner}/${page.params.repo}` };
			default:
				return null;
		}
	});
	// The added repositories, for the picker: again after a pick, which may have added one.
	function loadRepos() {
		void local
			.getLocal({})
			.then((r) => {
				repos = r.repos.map((x) => x.path);
				if (!repoPath && repos.length === 1) repoPath = repos[0];
			})
			.catch(() => {});
	}
	function pick(path: string) {
		repoPath = path;
		unadded = '';
		loadRepos();
	}
	const onSessionPage = $derived(page.route.id === '/local/terminal');
	$effect(() => {
		const q = about;
		if (!q) {
			unadded = '';
			return;
		}
		let current = true;
		void local
			.resolveRepository(q)
			.then(({ path }) => {
				if (!current) return;
				unadded = !path && q.repo ? q.repo : '';
				if (path) repoPath = path;
			})
			.catch(() => {});
		return () => (current = false);
	});
	$effect(() => {
		if (panelOpen) loadRepos();
	});

	// The sidebar narrows to its icon rail (⌘B, or the tab strip's chip).
	let collapsed = $state(false);
	function toggleRail(event: KeyboardEvent) {
		if (event.key !== 'b' || !(event.metaKey || event.ctrlKey) || event.altKey || event.shiftKey) return;
		event.preventDefault();
		collapsed = !collapsed;
	}

	// The open tabs; the one showing is the PR route's, or the local review's folder.
	const showing = $derived(
		page.route.id === '/pr/[owner]/[repo]/[index]'
			? tabKey({ repo: `${page.params.owner}/${page.params.repo}`, number: Number(page.params.index) })
			: page.route.id === '/local/review'
				? tabKey({ path: page.url.searchParams.get('path') ?? '' })
				: null
	);
	function show(t: OpenTab) {
		if ('path' in t) void goto(resolve(`/local/review?${t.query}`));
		else void goto(resolve('/pr/[owner]/[repo]/[index]', prParams(t.repo, t.number)));
	}
	const strip = $derived(
		openPrs.list.map((t) =>
			'path' in t
				? { id: tabKey(t), title: t.title || folderName(t.path), status: 'open' as const }
				: { id: tabKey(t), title: t.title || `${t.repo} #${t.number}`, number: t.number, status: 'open' as const }
		)
	);

	function select(key: string) {
		const t = openPrs.list.find((x) => tabKey(x) === key);
		if (t) show(t);
	}

	function close(key: string) {
		const next = closeTab(key, showing);
		if (next === null) void goto(resolve('/queue'));
		else if (next) show(next);
	}

	// The status bar: what runs, and a way to each of it.
	// A model call links to where its work shows (a PR's Guide or Review tab, a local review, a chat, a briefing).
	function callItem(call: QueueCall) {
		const t = queueTarget(call);
		const href =
			t.to === 'pr'
				? `${resolve('/pr/[owner]/[repo]/[index]', { owner: t.owner, repo: t.repo, index: t.index })}?tab=${t.tab}`
				: t.to === 'local'
					? `${resolve('/local/review')}?${t.query}`
					: t.to === 'chat'
						? `${resolve('/chat')}?chat=${encodeURIComponent(t.id)}`
						: t.to === 'queue'
							? resolve('/queue')
							: undefined;
		return { label: call.label, href, disabled: !href };
	}
	const sessionItem = (s: (typeof sessions.list)[number]) => ({
		label: sessionName(s),
		href: `${resolve('/local/terminal')}?id=${encodeURIComponent(s.id)}`
	});
	const statusItems = $derived.by(() => {
		const running = sessions.list.filter((s) => s.running);
		const wanting = sessions.list.filter((s) => s.attention);
		const items: StatusItemData[] = [
			{ id: 'health', label: server.failed ? 'server down' : 'server ok', beacon: server.failed ? 'down' : 'ok' }
		];
		if (modelQueue.running.length) {
			const { running: now, waiting } = modelQueue;
			items.push({
				id: 'model',
				testid: 'model-queue',
				label: `model: ${now.map((c) => c.label).join(', ')}${waiting.length ? ` · ${waiting.length} waiting` : ''}`,
				menu: [{ caption: 'Running' }, ...now.map(callItem), ...(waiting.length ? [{ caption: 'Waiting' }, ...waiting.map(callItem)] : [])]
			});
		}
		if (running.length)
			items.push({
				id: 'terminals',
				testid: 'terminal-count',
				label: `terminals ${running.length}`,
				title: 'Terminal sessions running',
				menu: [...running.map(sessionItem), { separator: true }, { label: 'All sessions', href: `${resolve('/local')}#terminals` }]
			});
		if (proposals.list.length || wanting.length)
			items.push({
				id: 'attention',
				testid: 'attention',
				separator: true,
				label: proposals.list.length ? '● A proposal waits for you' : '● A session wants you',
				menu: [
					...(proposals.list.length ? [{ label: 'Proposals in Local', href: `${resolve('/local')}#terminals` }] : []),
					...wanting.map(sessionItem)
				]
			});
		return items;
	});
</script>

<!-- In the app, links to other sites open in the default browser (a no-op in a browser tab). -->
<svelte:window onclick={openExternal} onkeydown={toggleRail} />

<svelte:head>
	<link rel="icon" href={favicon} />
</svelte:head>

<div class="h-dvh">
	<AppShell>
		{#snippet corner()}
			<!-- In the app the corner stays empty: the traffic lights sit there. -->
			{#if !inTauri()}<Brand compact={collapsed} />{/if}
		{/snippet}
		{#snippet sidebar()}
			<Sidebar {groups} {pinned} current={page.url.pathname} {collapsed} />
		{/snippet}
		{#snippet tabs()}
			<TabStrip
				tabs={strip}
				active={showing ?? undefined}
				onSelect={select}
				onClose={close}
				onNew={() => void goto(resolve('/queue'))}
				railCollapsed={collapsed}
				onToggleRail={() => (collapsed = !collapsed)}
			/>
		{/snippet}
		{#snippet status()}
			<StatusBar items={statusItems} />
		{/snippet}

		<div class="grid min-h-0 min-w-0 grid-cols-[minmax(0,1fr)] grid-rows-[auto_minmax(0,1fr)]">
			<div data-testid={server.failed ? 'server-failed' : undefined}>
				{#if server.failed}
					<Banner tone="danger" icon="alert">Anvil's server stopped working: {server.failed}. Restart Anvil.</Banner>
				{/if}
			</div>
			<div class="flex min-h-0 min-w-0">
				<div class="min-h-0 min-w-0 flex-1">{@render children()}</div>
				{#if !onSessionPage}
					{#if panelOpen}
						<RepoPanel path={repoPath} {unadded} {repos} onpick={pick} oncollapse={() => setPanel(false)} />
					{:else}
						<button type="button" class="shrink-0 border-l px-1 text-[length:var(--type-caption)] text-muted-foreground [writing-mode:vertical-rl]" onclick={() => setPanel(true)} aria-label="Open the repository session">
							Repository session
						</button>
					{/if}
				{/if}
			</div>
		</div>
	</AppShell>
</div>
