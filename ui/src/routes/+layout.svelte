<script lang="ts">
	import '../app.css';
	import { onMount, untrack } from 'svelte';
	import { page } from '$app/state';
	import { afterNavigate, goto } from '$app/navigation';
	import { resolve } from '$app/paths';
	import { AppShell, Banner, Brand, Sidebar, StatusBar, TabStrip, type NavGroupData, type NavItemData, type StatusItemData } from '@anvil/design-system';
	import favicon from '#lib/assets/favicon.svg';
	import { dock, dockRepository, folderName, sessionName, sessions, setDockOpen, showAllSessions, showInDock, watchTerminals } from '#lib/terminals.svelte.ts';
	import { proposals } from '#lib/issues.svelte.ts';
	import { inboxList } from '#lib/inbox.svelte.ts';
	import { modelQueue, watchModelQueue } from '#lib/modelQueue.svelte.ts';
	import { pollHealth, server } from '#lib/health.svelte.ts';
	import { unreachable } from '#lib/health.ts';
	import { closeTab, tabs as openPrs, updateTab } from '#lib/tabs.svelte.ts';
	import { tabKey, type OpenTab } from '#lib/tabs.ts';
	import { prParams } from '#lib/links.ts';
	import { queueTarget } from '#lib/queueLinks.ts';
	import type { QueueCall } from '../client/anvil/v1/agent_pb.ts';
	import { inTauri, openExternal } from '#lib/ipc.ts';
	import { listen } from '@tauri-apps/api/event';
	import TerminalDock from '#lib/TerminalDock.svelte';
	import { goal, issue, itsaplan as itsaplanApi, local, pr, terminal } from '#lib/api.ts';
	import { SCREEN_KEY, checkFor, isItsaplanPage, parseSaved, reopenTo, shouldSave } from '#lib/screen.ts';
	import { aiSessions, type Stop } from '#lib/aiSessions.ts';
	import { itsaplan, loadItsaplan } from '#lib/itsaplan.svelte.ts';
	import type { LayoutProps } from './$types';

	let { children }: LayoutProps = $props();

	/** The workbench's own page, in the Workbench sub-tab's iframe: no shell, no streams, no menu. */
	const bare = page.route.id === '/workbench';

	// The app reopens on the last screen (screen.ts): kept on every navigation; when the window opens on its start page
	// (`/`, Settings) it goes there instead, or to its nearest parent when it no longer loads. A browser tab keeps its own
	// URL, so it never restores.
	function savedScreen() {
		try {
			return parseSaved(localStorage.getItem(SCREEN_KEY));
		} catch {
			return null;
		}
	}
	const reopen = !bare && inTauri() && page.url.pathname === '/' && !page.url.search ? savedScreen() : null;
	/** Nothing shows in the content until the restore has gone, so Settings never flashes. */
	let restoring = $state(reopen !== null && reopen !== '/');
	afterNavigate(({ type }) => {
		const url = page.url.pathname + page.url.search;
		if (bare || !shouldSave(url, type === 'enter')) return;
		try {
			localStorage.setItem(SCREEN_KEY, url);
		} catch {
			// Storage full or refused: the app reopens on Settings.
		}
	});
	/** Whether `url` still loads: its page's own RPC answers (an error or 10 s without one is gone). */
	async function loads(url: string): Promise<boolean> {
		const options = { signal: AbortSignal.timeout(10_000) };
		const check = checkFor(url);
		try {
			if (check.kind === 'goal') await goal.getGoal({ id: check.id }, options);
			else if (check.kind === 'issue') await issue.getIssue({ id: check.id }, options);
			else if (check.kind === 'itsaplanIssue') await itsaplanApi.getItsaplanIssue({ id: BigInt(check.id) }, options);
			else if (check.kind === 'itsaplanDoc') await itsaplanApi.getDocument({ project: check.project, id: BigInt(check.id) }, options);
			else if (check.kind === 'itsaplanProject') await itsaplanApi.getProject({ key: check.key }, options);
			else if (check.kind === 'pr') await pr.getPr({ pr: { owner: check.owner, repo: check.repo, index: check.index } }, options);
			else if (check.kind === 'local') await pr.getPr({ pr: { owner: '', repo: '', index: 0, local: { path: check.path, mode: check.mode, base: check.base } } }, options);
			return true;
		} catch {
			return false;
		}
	}
	onMount(() => {
		if (!restoring || !reopen) return;
		// Only an itsaplan page waits on itsaplan (which asks its host), and no longer than a page's own check.
		const signedIn = isItsaplanPage(reopen)
			? itsaplanApi.getStatus({}, { signal: AbortSignal.timeout(10_000) }).then(
					(r) => !!r.status?.signedIn,
					() => false
				)
			: Promise.resolve(true);
		void Promise.all([loads(reopen), signedIn]).then(async ([ok, signed]) => {
			const to = reopenTo(page.url.pathname + page.url.search, reopen, ok, openPrs.list, signed);
			// eslint-disable-next-line svelte/no-navigation-without-resolve -- a saved path of this app, checked by parseSaved
			if (to) await goto(to, { replaceState: true }).catch(() => {});
			restoring = false;
		});
	});

	// Terminal sessions, the model queue (the status bar's streams) and the server's health (the failed banner,
	// polled: a stream here would hold one of the browser's six connections on every page).
	onMount(() => {
		if (bare) return;
		const abort = new AbortController();
		void watchTerminals(abort.signal);
		void watchModelQueue(abort.signal);
		void pollHealth(abort.signal);
		void loadItsaplan();
		// The app's menu bar (app/src-tauri/src/main.rs): ⌘W and ⌘, arrive here even when nothing has focus.
		const unlisten = inTauri() ? listen<string>('menu', (event) => menu(event.payload)) : undefined;
		return () => {
			abort.abort();
			void unlisten?.then((off) => off());
		};
	});
	function menu(id: string) {
		// The menu's keys reach this page even while the workbench has the keyboard: then they are the workbench's.
		const focused = document.activeElement;
		if (focused instanceof HTMLIFrameElement && focused.title === 'Workbench') {
			focused.contentWindow?.postMessage({ type: 'menu', id }, new URL(focused.src).origin);
			return;
		}
		if (id === 'close-tab' && showing) close(showing);
		else if (id === 'settings') void goto(resolve('/'));
	}


	// The inbox first, its badge live: everything that waits for the reader there: threads, proposals and manual steps.
	const waiting = $derived(inboxList.waiting + proposals.list.length + inboxList.steps.length + inboxList.ci.length);
	const work: NavGroupData = $derived({
		caption: 'Work',
		items: [
			{
				id: resolve('/inbox'),
				label: 'Inbox',
				icon: 'chat',
				href: resolve('/inbox'),
				badge: waiting ? String(waiting) : undefined,
				hot: waiting > 0,
				title: waiting ? `${waiting} waiting for you` : undefined
			},
			{ id: resolve('/overview'), label: 'Overview', icon: 'overview', href: resolve('/overview') },
			{ id: resolve('/queue'), label: 'Pull requests', icon: 'queue', href: resolve('/queue') },
			{ id: resolve('/local'), label: 'Local', icon: 'folder', href: resolve('/local') },
			{ id: resolve('/goals'), label: 'Goals', icon: 'target', href: resolve('/goals') },
			{ id: resolve('/work'), label: 'Work queue', icon: 'play', href: resolve('/work') }
		]
	});
	// itsaplan's section, only while signed in to it.
	const groups: NavGroupData[] = $derived(
		itsaplan.status?.signedIn
			? [work, { caption: 'itsaplan', items: [{ id: resolve('/itsaplan'), label: 'Projects', icon: 'panel', href: resolve('/itsaplan') }] }]
			: [work]
	);
	const pinned: NavItemData[] = [{ id: resolve('/'), label: 'Settings', icon: 'settings', href: resolve('/') }];

	// The terminal dock beside every page, about the repository this page is about (a review's folder, an issue, a
	// goal, a PR's repository), else the last one. A session's own page shows it at full width, so no dock there.
	// An issue's or a goal's page belongs to Goals, where they are listed; an itsaplan page to itsaplan's Projects.
	const railCurrent = $derived(
		page.route.id === '/local/issue' || page.route.id === '/local/goal'
			? resolve('/goals')
			: page.route.id?.startsWith('/itsaplan')
				? resolve('/itsaplan')
				: page.url.pathname
	);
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
				if (!repoPath && repos.length === 1) {
					repoPath = repos[0];
					dockRepository(repoPath);
				}
			})
			.catch(() => {});
	}
	function pick(path: string) {
		repoPath = path;
		dockRepository(path);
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
				if (path) {
					repoPath = path;
					dockRepository(path);
				}
			})
			.catch(() => {});
		return () => (current = false);
	});
	$effect(() => {
		if (!bare && dock.open) loadRepos();
	});

	// The sidebar narrows to its icon rail (⌘B, or the toggle in its foot).
	let collapsed = $state(false);
	function toggleRail(event: KeyboardEvent) {
		if (!(event.metaKey || event.ctrlKey) || event.altKey) return;
		// In the app, ⌘1–8 a tab by place, ⌘9 the last; ⌘⇧[ and ⌘⇧] the one before and after. A browser keeps these for its own tabs.
		const list = openPrs.list;
		const at = list.findIndex((t) => tabKey(t) === showing);
		const to = !inTauri()
			? -2
			: /^Digit[1-9]$/.test(event.code) && !event.shiftKey
			? event.code === 'Digit9' ? list.length - 1 : Number(event.code.slice(5)) - 1
			: event.shiftKey && event.code === 'BracketLeft' ? (at <= 0 ? list.length - 1 : at - 1)
				: event.shiftKey && event.code === 'BracketRight' ? (at + 1) % list.length
					: -2;
		if (to !== -2) {
			event.preventDefault();
			if (list[to]) show(list[to]);
			return;
		}
		if (event.key !== 'b' || event.shiftKey) return;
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
		// eslint-disable-next-line svelte/no-navigation-without-resolve -- the route is resolved; only the query (the sub-tab it was left on) is added
		else void goto(`${resolve('/pr/[owner]/[repo]/[index]', prParams(t.repo, t.number))}${t.query ? `?${t.query}` : ''}`);
	}

	// Each tab's dot: AI work for it running or waiting (from the model queue), a session in its folder wanting you,
	// work that finished while another tab showed, else plain.
	const busy = $derived(
		[...modelQueue.running, ...modelQueue.waiting].flatMap((call) =>
			call.pr && (call.kind === 'guide' || call.kind === 'review')
				? [call.pr.local ? tabKey({ path: call.pr.local.path }) : tabKey({ repo: `${call.pr.owner}/${call.pr.repo}`, number: call.pr.index })]
				: []
		)
	);
	// Work running in a tab keeps it (no longer a preview); when it ends while another tab shows, that tab is marked.
	let wasBusy: string[] = [];
	$effect(() => {
		const now = busy;
		untrack(() => {
			for (const key of now) updateTab(key, { preview: false });
			for (const key of wasBusy) if (!now.includes(key) && key !== showing) updateTab(key, { fresh: true });
		});
		wasBusy = now;
	});
	$effect(() => {
		const key = showing;
		if (key) untrack(() => updateTab(key, { fresh: false }));
	});
	const status = (t: OpenTab) =>
		busy.includes(tabKey(t))
			? ('running' as const)
			: 'path' in t && sessions.list.some((x) => x.attention && x.cwd === t.path)
				? ('attention' as const)
				: t.fresh
					? ('ready' as const)
					: ('open' as const);
	const strip = $derived(
		openPrs.list.map((t) =>
			'path' in t
				? { id: tabKey(t), title: t.title || folderName(t.path), status: status(t), preview: t.preview }
				: { id: tabKey(t), title: t.title || `${t.repo} #${t.number}`, number: t.number, status: status(t), preview: t.preview }
		)
	);

	function select(key: string) {
		const t = openPrs.list.find((x) => tabKey(x) === key);
		if (t) show(t);
	}

	function close(key: string) {
		const next = closeTab(key, showing);
		if (next === null) void goto(resolve('/overview'));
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
					: t.to === 'localPr'
					? `${resolve('/local/pr')}?${t.query}`
					: t.to === 'queue'
						? resolve('/queue')
						: undefined;
		return { label: call.label, href, disabled: !href };
	}
	// Every session, in the dock; a session's own page has none, so from there the list opens beside Local.
	function allSessions() {
		showAllSessions();
		if (onSessionPage) void goto(resolve('/local'));
	}
	// A session opens in the dock; on a session's own page (no dock there), on its page.
	const sessionItem = (s: (typeof sessions.list)[number]) =>
		onSessionPage ? { label: sessionName(s), href: `${resolve('/local/terminal')}?id=${encodeURIComponent(s.id)}` } : { label: sessionName(s), onselect: () => showInDock(s.id) };
	// Every running AI session, on every page (invariant 6): what it is, its goal, how long it has run, and a Stop.
	let now = $state(Date.now());
	$effect(() => {
		const tick = setInterval(() => (now = Date.now()), 15_000);
		return () => clearInterval(tick);
	});
	const stopping: Record<Stop, (s: { id: string; goalId: string }) => Promise<unknown>> = {
		pause: (s) => terminal.pauseSession({ id: s.id }),
		stop: (s) => terminal.stopTerminal({ id: s.id })
	};
	const ai = $derived(aiSessions(sessions.list, now));
	const statusItems = $derived.by(() => {
		const running = sessions.list.filter((s) => s.running);
		const wanting = sessions.list.filter((s) => s.attention);
		// In the app the server runs inside the window's process, so its health says nothing; the terminal helper (the
		// separate process that keeps sessions alive) is what can fail there, and its dot leads the terminals item.
		const app = inTauri();
		const away = unreachable(server);
		const items: StatusItemData[] = app
			? []
			: [{ id: 'health', label: server.failed ? 'server down' : away ? 'server unreachable' : 'server ok', beacon: server.failed || away ? 'down' : 'ok' }];
		if (modelQueue.running.length) {
			const { running: now, waiting } = modelQueue;
			items.push({
				id: 'model',
				testid: 'model-queue',
				label: `model: ${now.map((c) => c.label).join(', ')}${waiting.length ? ` · ${waiting.length} waiting` : ''}`,
				menu: [{ caption: 'Running' }, ...now.map(callItem), ...(waiting.length ? [{ caption: 'Waiting' }, ...waiting.map(callItem)] : [])]
			});
		}
		if (running.length || app)
			items.push({
				id: 'terminals',
				testid: 'terminal-count',
				label: `terminals ${running.length}`,
				title: sessions.problem || 'Terminal sessions running',
				...(app ? { beacon: sessions.problem ? 'down' : 'ok' } : {}),
				menu: [...running.map(sessionItem), { separator: true }, { label: 'All sessions', onselect: allSessions }]
			});
		if (ai.length)
			items.push({
				id: 'ai',
				testid: 'ai-sessions',
				label: `AI ${ai.length}`,
				title: 'AI sessions running',
				menu: ai.flatMap(({ s, elapsed, stop }) => [
					{ ...sessionItem(s), label: `${sessionName(s)} · ${elapsed}` },
					...(stop ? [{ label: `Stop ${sessionName(s)}`, onselect: () => void stopping[stop](s).catch(() => {}) }] : [])
				])
			});
		if (proposals.list.length || wanting.length)
			items.push({
				id: 'attention',
				testid: 'attention',
				separator: true,
				label: proposals.list.length ? '● A proposal waits for you' : '● A session wants you',
				menu: [
					...(proposals.list.length ? [{ label: 'Proposals', onselect: allSessions }] : []),
					...wanting.map(sessionItem)
				]
			});
		return items;
	});
</script>

<!-- In the app, links to other sites open in the default browser (a no-op in a browser tab). -->
<svelte:window onclick={openExternal} onkeydown={bare ? undefined : toggleRail} />

<svelte:head>
	<link rel="icon" href={favicon} />
</svelte:head>

{#if bare}
	{@render children()}
{:else}
	<div class="h-dvh">
		<AppShell>
			{#snippet corner()}
				<!-- In the app the traffic lights sit first in the corner (main.rs places them at x 14). The bar stays as it is
				     when the sidebar collapses. -->
				{#if inTauri()}<div class="h-full w-[66px] flex-none" data-tauri-drag-region></div>{/if}
				<Brand />
			{/snippet}
			{#snippet sidebar()}
				<Sidebar {groups} {pinned} current={railCurrent} {collapsed} onToggle={() => (collapsed = !collapsed)} />
			{/snippet}
			{#snippet tabs()}
				<TabStrip
					tabs={strip}
					active={showing ?? undefined}
					onSelect={select}
					onClose={close}
					onNew={() => void goto(resolve('/overview'))}
					onPin={(key: string) => updateTab(key, { preview: false })}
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
					<div class="min-h-0 min-w-0 flex-1">{#if !restoring}{@render children()}{/if}</div>
					{#if !onSessionPage}
						{#if dock.open}
							<TerminalDock path={repoPath} folder={page.route.id === '/local/review' ? (page.url.searchParams.get('path') ?? '') : ''} {unadded} {repos} onpick={pick} oncollapse={() => setDockOpen(false)} />
						{:else}
							<button type="button" class="shrink-0 border-l px-1 text-[length:var(--type-caption)] text-muted-foreground [writing-mode:vertical-rl]" onclick={() => setDockOpen(true)} aria-label="Open the terminal dock">
								Terminal
							</button>
						{/if}
					{/if}
				</div>
			</div>
		</AppShell>
	</div>
{/if}
