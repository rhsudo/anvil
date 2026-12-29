<script lang="ts">
	import '../app.css';
	import { onMount, untrack } from 'svelte';
	import { page } from '$app/state';
	import { afterNavigate, goto } from '$app/navigation';
	import { resolve } from '$app/paths';
	import { AppShell, Banner, Brand, Menu, Sidebar, StatusBar, TabStrip, statusItem, type MenuItemData, type NavGroupData, type NavItemData, type StatusItemData } from '@anvil/design-system';
	import favicon from '#lib/assets/favicon.svg';
	import { dock, dockRepository, openPair, sessionName, sessions, setDockOpen, showAllSessions, showInDock, watchTerminals } from '#lib/terminals.svelte.ts';
	import { proposals } from '#lib/issues.svelte.ts';
	import { modelQueue, watchModelQueue } from '#lib/modelQueue.svelte.ts';
	import { pollHealth, server } from '#lib/health.svelte.ts';
	import { activate, closeTabs, openBeside, openNew, pin, tabs as openTabs, unpin, updateTab, visit } from '#lib/tabs.svelte.ts';
	import { browserAccess, loadAccess } from '#lib/access.svelte.ts';
	import { pageOf } from '#lib/title.ts';
	import { pageName, tabKey, tabUrl, workKey, type Tab } from '#lib/tabs.ts';
	import { queueTarget } from '#lib/queueLinks.ts';
	import type { QueueCall } from '../client/anvil/v1/agent_pb.ts';
	import { inTauri, openExternal } from '#lib/ipc.ts';
	import { listen } from '@tauri-apps/api/event';
	import { onTapped, setBadge } from '#lib/notifications.ts';
	import { goal, issue, local, pr } from '#lib/api.ts';
	import { applyScale, drawPhoneScale, savedScale } from '#lib/appScale.ts';
	import { SCREEN_KEY, checkFor, parseSaved, reopenTo, shouldSave } from '#lib/screen.ts';
	import { MODES, chooseMode, inboxWaiting, modeSwitch, modelRunsShow, runningSessions, serverWord, stopSession } from '#lib/shell/state.svelte.ts';
	import Phone from '#lib/shell/Phone.svelte';
	import ModeQuestion from '#lib/shell/ModeQuestion.svelte';
	import { aboveKeyboard, phoneScale, phoneWindow } from '#lib/phone.svelte.ts';
	import { assistant, mode, pairAvailable } from '#lib/mode.svelte.ts';
	import { Mode } from '../client/anvil/v1/settings_pb.ts';
	import type { LayoutProps } from './$types';

	let { children }: LayoutProps = $props();

	/** The phone's layout: the page stays where it is, and only what is around it changes. */
	const phone = $derived(phoneWindow());
	/** The console, the desktop's alone: a phone never downloads the terminal. Once drawn it stays, with what was typed in it. */
	let Console = $state<typeof import('#lib/TerminalDock.svelte').default>();
	$effect(() => {
		if (phone || bare || Console) return;
		import('#lib/TerminalDock.svelte').then(
			(m) => (Console = m.default),
			(e: unknown) => console.error('Anvil: the console did not load', e)
		);
	});

	/** The workbench's own page, in the Workbench sub-tab's iframe: no shell, no streams, no menu. */
	const bare = page.route.id === '/workbench';
	// The size of a phone's text: before the first paint, and as it is changed.
	$effect.pre(() => drawPhoneScale(phone && !bare ? phoneScale.now : 100));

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
			else if (check.kind === 'pr') await pr.getPr({ pr: { owner: check.owner, repo: check.repo, index: check.index } }, options);
			else if (check.kind === 'local') await pr.getPr({ pr: { owner: '', repo: '', index: 0, local: { path: check.path, mode: check.mode, base: check.base } } }, options);
			return true;
		} catch {
			return false;
		}
	}
	onMount(() => {
		if (!restoring || !reopen) return;
		void loads(reopen).then(async (ok) => {
			const to = reopenTo(page.url.pathname + page.url.search, reopen, ok, openTabs.list);
			// eslint-disable-next-line svelte/no-navigation-without-resolve -- a saved path of this app, checked by parseSaved
			if (to) await goto(to, { replaceState: true }).catch(() => {});
			restoring = false;
		});
	});

	// Terminal sessions, the model queue (the status bar's streams) and the server's health (the failed banner,
	// polled: a stream here would hold one of the browser's six connections on every page).
	onMount(() => {
		if (bare) return;
		if (inTauri() && savedScale() !== 100) void applyScale(savedScale()).catch((e: unknown) => console.error('The saved scale was not applied:', e));
		const abort = new AbortController();
		void watchTerminals(abort.signal);
		void watchModelQueue(abort.signal);
		void pollHealth(abort.signal);
		// eslint-disable-next-line svelte/no-navigation-without-resolve -- a path of this app, from its own server
		const tapped = onTapped((path) => void goto(path));
		// The app's menu bar (crates/desktop/src/main.rs): ⌘W and ⌘, arrive here even when nothing has focus.
		const unlisten = inTauri() ? listen<string>('menu', (event) => menu(event.payload)) : undefined;
		return () => {
			abort.abort();
			tapped();
			void unlisten?.then((off) => off());
		};
	});
	function menu(id: string) {
		// From the menu bar icon, which has just shown the window.
		if (id === 'open') return;
		if (id.startsWith('session:')) return openFromIcon(id.slice('session:'.length));
		// The menu's keys reach this page even while the workbench has the keyboard: then they are the workbench's.
		const focused = document.activeElement;
		if (focused instanceof HTMLIFrameElement && focused.title === 'Workbench') {
			focused.contentWindow?.postMessage({ type: 'menu', id }, new URL(focused.src).origin);
			return;
		}
		if (id === 'close-tab' && openTabs.active) close(openTabs.active);
		else if (id === 'settings') void goto(resolve('/'));
	}

	const waiting = $derived(inboxWaiting());
	// Not before the lists are in: the icon keeps the last count.
	$effect(() => {
		if (sessions.loaded) setBadge(waiting);
	});
	// The inbox and the overview first, uncaptioned; then review, then the work.
	const top: NavGroupData = $derived({
		caption: '',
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
			{ id: resolve('/overview'), label: 'Overview', icon: 'overview', href: resolve('/overview') }
		]
	});
	// Goals are AI work: Quiet mode leaves them out of the rail.
	const work: NavGroupData = $derived({
		caption: 'Work',
		items: [
			{ id: resolve('/issues'), label: 'Issues', icon: 'file', href: resolve('/issues') },
			...(assistant() ? [{ id: resolve('/goals'), label: 'Goals', icon: 'target' as const, href: resolve('/goals') }] : []),
			{ id: resolve('/work'), label: 'Work queue', icon: 'play', href: resolve('/work') },
			{ id: resolve('/local'), label: 'Local', icon: 'folder', href: resolve('/local') },
			{ id: resolve('/files'), label: 'Files', icon: 'file', href: resolve('/files') }
		]
	});
	const review: NavGroupData = { caption: 'Review', items: [{ id: resolve('/queue'), label: 'Pull requests', icon: 'queue', href: resolve('/queue') }] };
	const groups: NavGroupData[] = $derived([top, review, work]);
	const pinned: NavItemData[] = [{ id: resolve('/'), label: 'Settings', icon: 'settings', href: resolve('/') }];

	// The terminal dock beside every page, about the repository this page is about (a review's folder, an issue, a
	// goal, a PR's repository), else the last one. A session's own page shows it at full width, so no dock there.
	// An issue's page belongs to Issues and a goal's to Goals, where they are listed.
	const railCurrent = $derived(
		page.route.id === '/local/issue'
			? resolve('/issues')
			: page.route.id === '/local/goal'
				? resolve('/goals')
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
	// eslint-disable-next-line svelte/no-navigation-without-resolve -- the route is resolved; only the query differs
	const openFromIcon = (id: string) => void (onSessionPage ? goto(`${resolve('/local/terminal')}?id=${encodeURIComponent(id)}`) : showInDock(id));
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
		const list = openTabs.list;
		const at = list.findIndex((t) => t.id === openTabs.active);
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

	// The tabs: each is a page. A visit changes the tab showing, unless it is held (pinned, or AI work runs for its page):
	// then the visit opens in a new tab beside it (tabs.ts). A tab's name is its page's own title.
	function show(t: Tab) {
		activate(t.id);
		// eslint-disable-next-line svelte/no-navigation-without-resolve -- a path of this app, kept by the tab
		void goto(t.url);
	}
	const here = () => tabUrl(page.url.pathname + page.url.search);
	const held = (t: Tab) => !!t.pinned || busy.includes(workKey(t.url) ?? '');
	onMount(() => void loadAccess().catch((e: unknown) => console.error('Anvil: its name did not load', e)));
	afterNavigate(({ type }) => {
		// The window's first load at `/` while the restore runs is not a visit: the restore's own navigation is.
		if (bare || (type === 'enter' && restoring)) return;
		// The phone shows one page at a time: none is kept in a tab beside it, where Back would lose its way.
		visit(here(), phone ? () => false : held, type === 'enter');
	});
	onMount(() => {
		if (bare) return;
		// The page's title names its tab, without this Anvil's name; until it has one, its address does.
		const name = () => {
			const t = openTabs.list.find((x) => x.id === openTabs.active);
			if (!t || t.url !== here()) return;
			updateTab(t.id, { title: pageOf(document.title, browserAccess.now?.name ?? '') });
		};
		const titles = new MutationObserver(name);
		titles.observe(document.head, { subtree: true, childList: true, characterData: true });
		// ⌘-click or middle-click on a link of the app opens it in a new tab beside this one.
		const aside = (event: MouseEvent) => {
			const newTab = event.button === 1 || (event.button === 0 && (event.metaKey || event.ctrlKey));
			const link = event.target instanceof Element ? event.target.closest('a[href]') : null;
			if (!newTab || !(link instanceof HTMLAnchorElement) || link.target || link.hasAttribute('download')) return;
			const url = new URL(link.href);
			if (url.origin !== location.origin) return;
			event.preventDefault();
			openBeside(url.pathname + url.search);
		};
		document.addEventListener('click', aside, true);
		document.addEventListener('auxclick', aside, true);
		return () => {
			titles.disconnect();
			document.removeEventListener('click', aside, true);
			document.removeEventListener('auxclick', aside, true);
		};
	});

	// Each tab's dot: AI work for its page running or waiting (from the model queue), a session in its folder wanting you,
	// work that finished while another tab showed, else none.
	const busy = $derived(
		[...modelQueue.running, ...modelQueue.waiting].flatMap((call) =>
			assistant() && call.pr && (call.kind === 'guide' || call.kind === 'review')
				? [call.pr.local ? tabKey({ path: call.pr.local.path, number: call.pr.index }) : tabKey({ repo: `${call.pr.owner}/${call.pr.repo}`, number: call.pr.index })]
				: []
		)
	);
	// When work ends while another tab shows, its tabs are marked.
	let wasBusy: string[] = [];
	$effect(() => {
		const now = busy;
		untrack(() => {
			for (const t of openTabs.list) {
				const key = workKey(t.url);
				if (key && wasBusy.includes(key) && !now.includes(key) && t.id !== openTabs.active) updateTab(t.id, { fresh: true });
			}
		});
		wasBusy = now;
	});
	$effect(() => {
		const id = openTabs.active;
		if (id) untrack(() => updateTab(id, { fresh: false }));
	});
	function status(t: Tab) {
		const key = workKey(t.url);
		if (key && busy.includes(key)) return 'running' as const;
		// A local review's folder (a Local PR's tab is about its PR, not the folder's sessions).
		const path = key?.startsWith('local:') && !/#\d+$/.test(key) ? key.slice(6) : null;
		if (path && sessions.list.some((x) => x.attention && x.cwd === path)) return 'attention' as const;
		return t.fresh ? ('ready' as const) : undefined;
	}
	const strip = $derived(openTabs.list.map((t) => ({ id: t.id, title: t.title || pageName(t.url), status: status(t), pinned: t.pinned })));

	function select(id: string) {
		const t = openTabs.list.find((x) => x.id === id);
		if (t) show(t);
	}

	/** Closes the tabs `pick` picks; `focus` shows first (Close others keeps the right-clicked tab showing). */
	function closing(pick: (t: Tab) => boolean, focus?: string) {
		if (focus) activate(focus);
		const next = closeTabs(pick);
		if (!next) {
			// Nothing left: a new tab on the Overview, as a browser opens its start page.
			openNew('/overview');
			void goto(resolve('/overview'));
		} else if (next.url !== here()) show(next);
	}
	const close = (id: string) => closing((t) => t.id === id);

	function newTab() {
		openNew('/overview');
		void goto(resolve('/overview'));
	}

	// The status bar: what runs, and a way to each of it.
	// A model call links to where its work shows (a PR's Guide or Review tab, a local review, a chat, a briefing, or
	// Pair's pane for its own repository).
	function callItem(call: QueueCall) {
		const t = queueTarget(call);
		if (t.to === 'pair') {
			const available = pairAvailable();
			return {
				label: call.label,
				hint: available ? undefined : 'Pair is hidden in Quiet mode',
				disabled: !available,
				onselect: available ? () => openPair(t.repo) : undefined
			};
		}
		const href =
			t.to === 'pr'
				? `${resolve('/pr/[owner]/[repo]/[index]', { owner: t.owner, repo: t.repo, index: t.index })}?tab=${t.tab}`
				: t.to === 'local'
					? `${resolve('/local/review')}?${t.query}`
					: t.to === 'localPr'
					? `${resolve('/local/pr')}?${t.query}`
					: t.to === 'queue'
						? resolve('/queue')
						: t.to === 'overview'
						? resolve('/overview')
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
	let modeMenuOpen = $state(false);
	let modeAnchor = $state<HTMLButtonElement>();
	const modeText = $derived(
		mode.current === Mode.PAIR ? 'PAIR MODE' : mode.current === Mode.QUIET ? 'QUIET MODE' : 'ASSISTANT MODE'
	);
	const modeItems = $derived<MenuItemData[]>(
		MODES.map((m) => ({ label: `${mode.current === m.mode ? '✓ ' : ''}${m.name}`, hint: m.hint, onselect: () => void chooseMode(m.mode) }))
	);
	const ai = $derived(runningSessions());
	const statusItems = $derived.by(() => {
		const running = sessions.list.filter((s) => s.running);
		const wanting = sessions.list.filter((s) => s.attention && (assistant() || s.kind === 'shell'));
		// In the app the server runs inside the window's process, so its health says nothing; the terminal helper (the
		// separate process that keeps sessions alive) is what can fail there, and its dot leads the terminals item.
		const app = inTauri();
		const items: StatusItemData[] = app ? [] : [{ id: 'health', label: `server ${serverWord()}`, beacon: serverWord() === 'ok' ? 'ok' : 'down' }];
		if (modelQueue.running.length) {
			const { running: now, waiting } = modelQueue;
			items.push({
				id: 'model',
				testid: 'model-queue',
				hidden: !modelRunsShow(),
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
				hidden: !assistant(),
				label: `AI ${ai.length}`,
				title: 'AI sessions running',
				menu: ai.flatMap(({ s, elapsed, stop }) => [
					{ ...sessionItem(s), label: `${sessionName(s)} · ${elapsed}` },
					...(stop ? [{ label: `Stop ${sessionName(s)}`, onselect: () => void stopSession(stop, s.id).catch(() => {}) }] : [])
				])
			});
		const proposed = assistant() ? proposals.list.length : 0;
		if (proposed || wanting.length)
			items.push({
				id: 'attention',
				testid: 'attention',
				separator: true,
				label: proposed ? '● A proposal waits for you' : '● A session wants you',
				menu: [
					...(proposed ? [{ label: 'Proposals', onselect: allSessions }] : []),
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
	<!-- The name under the icon on an iPhone's home screen; the other tags for it are in app.html, built before the name is known. -->
	{#if browserAccess.now}<meta name="apple-mobile-web-app-title" content={browserAccess.now.name} />{/if}
</svelte:head>

{#if bare}
	{@render children()}
{:else}
	<!-- Clear of a phone's notch, on either side when it is turned. The phone's own bars leave room above and below themselves. -->
	<div class="relative h-[calc(100dvh/var(--phone-scale,1))] pr-[env(safe-area-inset-right)] pl-[env(safe-area-inset-left)] {phone ? '' : 'pt-[env(safe-area-inset-top)] pb-[env(safe-area-inset-bottom)]'}" style={phone ? aboveKeyboard() : undefined}>
		<AppShell bars={!phone}>
			{#snippet corner()}
				<!-- In the app the traffic lights sit first in the corner (main.rs places them at x 14). The bar stays as it is
				     when the sidebar collapses. -->
				{#if inTauri()}<div class="h-full w-[calc(66px/var(--app-scale,1))] flex-none" data-tauri-drag-region></div>{/if}
				<Brand name={browserAccess.now?.name} />
			{/snippet}
			{#snippet sidebar()}
				<Sidebar {groups} {pinned} current={railCurrent} {collapsed} onToggle={() => (collapsed = !collapsed)} />
			{/snippet}
			{#snippet tabs()}
				<TabStrip
					tabs={strip}
					active={openTabs.active || undefined}
					onSelect={select}
					onClose={close}
					onNew={newTab}
					onPin={pin}
					onUnpin={unpin}
					onCloseOthers={(id: string) => closing((t) => t.id !== id, id)}
					onCloseAll={() => closing(() => true)}
				/>
			{/snippet}
			{#snippet status()}
				<StatusBar items={statusItems}>
					{#snippet right()}
						{#if mode.known}
							<button
								bind:this={modeAnchor}
								type="button"
								class="{statusItem} font-semibold tracking-wide {mode.current === Mode.QUIET ? 'text-muted-foreground' : 'text-primary'}"
								data-testid="mode-toggle"
								aria-haspopup="menu"
								aria-expanded={modeMenuOpen}
								title={mode.current === Mode.PAIR
									? 'Pair mode: only Pair shows. Click to switch mode.'
									: mode.current === Mode.QUIET
										? 'Quiet mode: no AI starts or shows. Click to switch mode.'
										: 'Assistant mode. Click to switch mode.'}
								onclick={() => (modeMenuOpen = !modeMenuOpen)}
							>
								{modeText}
							</button>
							<Menu bind:open={modeMenuOpen} anchor={modeAnchor} align="end" items={modeItems} />
						{/if}
					{/snippet}
				</StatusBar>
			{/snippet}

			<Phone on={phone}>
				{#snippet banners()}
					<div data-testid={server.failed ? 'server-failed' : undefined}>
						{#if modeSwitch.error}
							<Banner tone="danger" icon="alert">Switching the mode failed: {modeSwitch.error}</Banner>
						{/if}
						{#if server.failed}
							<Banner tone="danger" icon="alert">Anvil's server stopped working: {server.failed}. Restart Anvil.</Banner>
						{/if}
					</div>
				{/snippet}

				<div class="flex min-h-0 min-w-0">
					<!-- The console expanded covers the page; the page stays drawn under it, as it was. -->
					<div class="min-h-0 min-w-0 flex-1 {dock.open && dock.expanded && !onSessionPage && !phone ? 'hidden' : ''}">{#if !restoring}{@render children()}{/if}</div>
					{#if !onSessionPage && Console}
						<!-- Folded, the console stays drawn (hidden): opening it again shows its layout as it was. -->
						<div class="min-h-0 {dock.open && !phone ? (dock.expanded ? 'flex min-w-0 flex-1' : 'flex') : 'hidden'}">
							<Console path={repoPath} folder={page.route.id === '/local/review' ? (page.url.searchParams.get('path') ?? '') : ''} {unadded} {repos} onpick={pick} oncollapse={() => setDockOpen(false)} />
						</div>
						{#if !dock.open && !phone}
							<button type="button" class="shrink-0 bg-sidebar px-1.5 text-[12px] text-muted-foreground [writing-mode:vertical-rl] hover:text-foreground" onclick={() => setDockOpen(true)} aria-label="Open the console">
								Console
							</button>
						{/if}
					{/if}
				</div>
			</Phone>
		</AppShell>
	</div>
	<ModeQuestion />
{/if}
