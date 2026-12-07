<script lang="ts">
	import '../app.css';
	import { onMount } from 'svelte';
	import { page } from '$app/state';
	import { goto } from '$app/navigation';
	import { resolve } from '$app/paths';
	import { AppShell, Banner, Brand, Sidebar, StatusBar, TabStrip, type NavGroupData, type NavItemData, type StatusItemData } from '@anvil/design-system';
	import favicon from '#lib/assets/favicon.svg';
	import { folderName, kindLabel, sessions, watchTerminals } from '#lib/terminals.svelte.ts';
	import { proposals } from '#lib/issues.svelte.ts';
	import { modelQueue, watchModelQueue } from '#lib/modelQueue.svelte.ts';
	import { pollHealth, server } from '#lib/health.svelte.ts';
	import { closeTab, tabs as openPrs } from '#lib/tabs.svelte.ts';
	import { tabKey, type OpenPr } from '#lib/tabs.ts';
	import { prParams } from '#lib/links.ts';
	import { queueTarget } from '#lib/queueLinks.ts';
	import type { QueueCall } from '../client/anvil/v1/agent_pb.ts';
	import { inTauri, openExternal } from '#lib/ipc.ts';
	import type { LayoutProps } from './$types';

	let { children }: LayoutProps = $props();

	// Terminal sessions, the model queue (the status bar's streams) and the server's health (the failed banner,
	// polled: a stream here would hold one of the browser's six connections on every page).
	onMount(() => {
		const abort = new AbortController();
		void watchTerminals(abort.signal);
		void watchModelQueue(abort.signal);
		void pollHealth(abort.signal);
		return () => abort.abort();
	});

	// A PR's diff (or a local review's, or a terminal) fills the pane; screens not yet ported keep their column.
	// shortcut: the split goes as each screen moves to the design system (goals/ui-redesign, groups 2-4).
	// Screens on the design system fill the pane with their own toolbar; the redesign adds each as it ports it.
	const ported = $derived(page.route.id === '/overview' || page.route.id === '/queue' || page.route.id === '/pr/[owner]/[repo]/[index]');
	const wide = $derived((page.route.id?.startsWith('/pr/') || page.route.id === '/local/review' || page.route.id === '/local/terminal') ?? false);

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

	// The sidebar narrows to its icon rail (⌘B, or the tab strip's chip).
	let collapsed = $state(false);
	function toggleRail(event: KeyboardEvent) {
		if (event.key !== 'b' || !(event.metaKey || event.ctrlKey) || event.altKey || event.shiftKey) return;
		event.preventDefault();
		collapsed = !collapsed;
	}

	// The open PRs; the one showing is the PR route's.
	const showing = $derived(
		page.route.id === '/pr/[owner]/[repo]/[index]' ? tabKey({ repo: `${page.params.owner}/${page.params.repo}`, number: Number(page.params.index) }) : null
	);
	const showPr = (pr: OpenPr) => goto(resolve('/pr/[owner]/[repo]/[index]', prParams(pr.repo, pr.number)));
	const strip = $derived(
		openPrs.list.map((pr) => ({ id: tabKey(pr), title: pr.title || `${pr.repo} #${pr.number}`, number: pr.number, status: 'open' as const }))
	);

	function select(key: string) {
		const pr = openPrs.list.find((t) => tabKey(t) === key);
		if (pr) void showPr(pr);
	}

	function close(key: string) {
		const next = closeTab(key, showing);
		if (next === null) void goto(resolve('/queue'));
		else if (next) void showPr(next);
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
		label: `${kindLabel(s.kind)} · ${folderName(s.cwd)}`,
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
			{#if ported}
				<div class="min-h-0">{@render children()}</div>
			{:else if wide}
				<div class="flex min-h-0 flex-col px-6 pt-4">{@render children()}</div>
			{:else}
				<div class="min-h-0 overflow-y-auto">
					<!-- The bottom space is a spacer after the content: padding inside this full-height box would sit under
					     the fold when a page overflows it, and Chat needs the full height. -->
					<div class="mx-auto h-full max-w-5xl px-6 pt-6 after:block after:h-6 after:content-['']">{@render children()}</div>
				</div>
			{/if}
		</div>
	</AppShell>
</div>
