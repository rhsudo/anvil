<!--
	The console, pinned to the right of every page: every session opens here, in a tab. A tab is one session or a group
	of them split side by side or one above the other, nested (Split right, Split down; a tab dragged onto a terminal's
	edge joins it there); Unsplit gives each its own tab again. The layout is the reader's: it doesn't follow the page,
	survives a restart (kept in the browser), and stays as it is when the console expands over the page or folds away.
	Only the shown tab's terminals are drawn. A session that ends leaves its tab. The switcher lists every running session (this page's first) and marks one that
	wants the reader. New session: the page's repository session (Claude Code or pi; Resume an ended one), or another
	session in its folder. A PR whose repository isn't added: Add repository.
-->
<script lang="ts">
	import { resolve } from '$app/paths';
	import { ConnectError } from '@connectrpc/connect';
	import { btn, Checkbox, Icon, iconBtn, Menu, SelectField, tabItem, tabs, type MenuItemData } from '@anvil/design-system';
	import { local, terminal } from './api.ts';
	import CancelSession from './CancelSession.svelte';
	import Terminal from './Terminal.svelte';
	import StartGoal from './StartGoal.svelte';
	import SessionPanels from './SessionPanels.svelte';
	import NewTerminal from './NewTerminal.svelte';
	import SearchPane from './SearchPane.svelte';
	import PairPane from './PairPane.svelte';
	import PiModel from './PiModel.svelte';
	import SidePanel from './SidePanel.svelte';
	import { dismissable, dismissEnded, dock, folderName, joinPair, joinSearch, joinShown, joinTab, kindLabel, openPair, openSearch, saveConsole, separate, sessionName, sessions, setExpanded, showAllSessions, showInDock, unsplit } from './terminals.svelte.ts';
	import { isLive, isPane, isPairPane, isSearchPane, paneId, paneIdsOf, panesOf, sessionsOf, stateLabel, type Node, type Pane, type Side, type Split, type Tab } from './consoleLayout.ts';
	import TerminalList from './TerminalList.svelte';
	import { short } from './duration.ts';
	import { assistant, pairAvailable } from './mode.svelte.ts';
	import type { TerminalSession } from '../client/anvil/v1/terminal_pb.ts';

	let {
		path,
		folder = '',
		unadded,
		repos,
		onpick,
		oncollapse
	}: {
		/** The repository the page is about (else the last one): new sessions start there. */
		path: string;
		/** The page's own folder when it has one (a local review's worktree): new sessions start there. */
		folder?: string;
		unadded: string;
		repos: string[];
		onpick: (path: string) => void;
		oncollapse: () => void;
	} = $props();

	const KINDS = [
		{ kind: 'claude', label: 'Claude Code' },
		{ kind: 'pi', label: 'pi' }
	];
	// Quiet mode leaves Claude Code and pi sessions out of the console (kept, and back with Assistant mode).
	const visible = $derived(assistant() ? sessions.list : sessions.list.filter((s) => s.kind === 'shell'));
	// The repository's sessions, newest first. Each CLI's: its live one, else its newest ended one (Resume reopens it).
	const mine = $derived(visible.filter((s) => s.purpose === 'repo' && s.cwd === path));
	const perKind = $derived(
		KINDS.map((k) => {
			const of = mine.filter((s) => s.kind === k.kind);
			return { ...k, session: of.find(isLive) ?? of[0] };
		})
	);

	const byId = $derived(new Map(visible.map((s) => [s.id, s])));
	// A pane zoomed in its group, by tab: it fills the console at its width until restored. The other panes are only
	// hidden, so their terminals keep running and need no reconnect.
	let zoomed = $state<Record<string, string>>({});
	const zoomOf = (t: Tab) => (zoomed[t.key] && paneIdsOf(t.root).includes(zoomed[t.key]) ? zoomed[t.key] : '');
	const zoom = (t: Tab, id: string) => (zoomed[t.key] = zoomOf(t) === id ? '' : id);
	/** The node with hidden Pair panes pruned for Quiet mode; unchanged (same object) when no Pair pane is hidden. */
	function withoutHiddenPair(n: Node): Node | undefined {
		if (isPane(n)) return isPairPane(n) && !pairAvailable() ? undefined : n;
		const a = withoutHiddenPair(n.a);
		const b = withoutHiddenPair(n.b);
		if (a === n.a && b === n.b) return n;
		return a && b ? { ...n, a, b } : (a ?? b);
	}
	const paneShown = (pane: Pane) =>
		pane.kind !== 'pair' &&
		(pane.kind === 'search' || byId.has(pane.session) || !sessions.list.some((s) => s.id === pane.session));
	const tabShown = (t: Tab) => {
		const panes = panesOf(t.root);
		const others = panes.filter((pane) => pane.kind !== 'pair');
		if (!others.every(paneShown)) return false;
		const pairVisible = panes.some((pane) => pane.kind === 'pair') && pairAvailable();
		return pairVisible || others.length > 0;
	};
	const shownTabs = $derived(
		dock.tabs
			.filter(tabShown)
			.map((t) => {
				const root = withoutHiddenPair(t.root) ?? t.root;
				if (root === t.root) return t;
				const ids = paneIdsOf(root);
				return { ...t, root, focus: ids.includes(t.focus) ? t.focus : (ids[0] ?? '') };
			})
	);
	// A hidden active tab (a Claude Code session in Quiet mode) shows the first shown one instead.
	const active = $derived(shownTabs.find((t) => t.key === dock.active) ?? shownTabs[0]);
	const focusedPane = $derived(active ? panesOf(active.root).find((pane) => paneId(pane) === active.focus) : undefined);
	const focused = $derived(focusedPane?.kind === 'session' ? byId.get(focusedPane.session) : undefined);
	const focusedSearch = $derived(focusedPane?.kind === 'search');
	const focusedPair = $derived(focusedPane?.kind === 'pair');
	const grouped = $derived(!!active && !isPane(active.root));
	const paneName = (pane: Pane) => {
		if (isSearchPane(pane)) return 'Search';
		if (isPairPane(pane)) return 'Pair';
		const s = byId.get(pane.session);
		return s ? sessionName(s) : '…';
	};
	/** A pane's tooltip: a session's name and what it is for, or the Search or Pair pane's purpose. */
	const paneTitle = (pane: Pane) => {
		if (isSearchPane(pane)) return 'Search · the web';
		if (isPairPane(pane)) return 'Pair · this repository';
		const s = byId.get(pane.session);
		return s ? `${sessionName(s)} · ${purposeOf(s)}` : '…';
	};
	const tabName = (t: Tab) => panesOf(t.root).map(paneName).join(' + ');
	const tabTitle = (t: Tab) => panesOf(t.root).map(paneTitle).join(' + ');
	/** The console shows its tabs (not New session, not the list of every session). */
	const showingTabs = $derived(!dock.adding && !dock.all && shownTabs.length > 0);

	// The switcher: this page's running sessions first, then the rest.
	const here = (s: TerminalSession) => [path, folder].some((f) => f && (s.cwd === f || s.worktree === f));
	const PURPOSE: Record<string, string> = { repo: 'repository', issue: 'new issue', work: 'goal work', council: 'plan council' };
	const purposeOf = (s: TerminalSession) => PURPOSE[s.purpose] ?? kindLabel(s.kind);
	const running = $derived(visible.filter((s) => s.running));
	const row = (s: TerminalSession): MenuItemData => ({
		label: `${s.id === focused?.id && showingTabs ? '✓ ' : ''}${sessionName(s)}`,
		hint: `${purposeOf(s)}${s.attention ? ' · wants you' : ''}${s.heldSinceMs ? ' · messages wait' : ''}`,
		onselect: () => showInDock(s.id)
	});
	const items = $derived<MenuItemData[]>([
		...(running.some(here) ? [{ caption: path ? `This repository · ${folderName(path)}` : 'This page' }, ...running.filter(here).map(row)] : []),
		...(running.some((s) => !here(s)) ? [{ separator: true }, { caption: 'Elsewhere' }, ...running.filter((s) => !here(s)).map(row)] : []),
		{ separator: true },
		{ label: 'Search', hint: 'Search the web', onselect: openSearch },
		...(pairAvailable() && path ? [{ label: 'Pair', hint: 'Ask about this repository', onselect: () => openPair(path) }] : []),
		{ separator: true },
		{ label: `${dock.all ? '✓ ' : ''}All sessions, ended ones too`, onselect: showAllSessions }
	]);
	const title = $derived(dock.adding ? 'New session' : dock.all ? 'All sessions' : focusedSearch ? 'Search' : focusedPair ? 'Pair' : focused ? sessionName(focused) : 'Console');
	// Another session waits for the reader: a dot on the closed switcher.
	const waiting = $derived(visible.some((s) => s.attention && s.id !== focused?.id));
	let switcher = $state<HTMLButtonElement>();
	let listing = $state(false);

	// Split right / Split down: a running session not in the shown tab joins it there, or a new one.
	let splitting = $state<false | 'right' | 'bottom'>(false);
	let splitAnchor = $state<Record<string, HTMLButtonElement | undefined>>({});
	const splitItems = (side: Side): MenuItemData[] => {
		const shown = new Set(active ? paneIdsOf(active.root) : []);
		const others = running.filter((s) => !shown.has(s.id));
		return [
			{ label: 'Search', hint: 'Search the web', onselect: () => joinSearch(side) },
			...(pairAvailable() && path ? [{ label: 'Pair', hint: 'Ask about this repository', onselect: () => joinPair(path, side) }] : []),
			{ separator: true },
			...(others.length ? [{ caption: 'A running session' }, ...others.map((s) => ({ label: sessionName(s), hint: purposeOf(s), onselect: () => joinShown(s.id, side) }))] : []),
			...(others.length ? [{ separator: true }] : []),
			{ label: 'New session…', onselect: () => (dock.adding = side) }
		];
	};

	let error = $state('');
	let busy = $state(false);
	async function act(call: () => Promise<unknown>) {
		error = '';
		busy = true;
		try {
			await call();
		} catch (e) {
			error = ConnectError.from(e).rawMessage;
		} finally {
			busy = false;
		}
	}
	/** A new session is shown where it was asked for: its own tab, or beside the shown one. */
	function started(id: string) {
		if (!id) return;
		const side = dock.adding;
		if (side && side !== 'tab') joinShown(id, side);
		else showInDock(id);
	}
	/** The model the repository's pi session starts on. */
	let repoModel = $state('');
	const start = (kind: string) =>
		act(async () => started((await terminal.startTerminal({ kind, cwd: path, purpose: 'repo', model: kind === 'pi' ? repoModel : '' })).session?.id ?? ''));
	const resume = (id: string) =>
		act(async () => {
			await terminal.resumeSession({ id });
			started(id);
		});
	let addFolder = $state('');
	const add = (path: string) => act(async () => path && onpick((await local.addRepo({ path })).path));
	const choose = () => act(async () => add((await local.pickFolder({})).path));

	// A tab dragged onto a terminal: the edge nearest the pointer is where it joins.
	let dragging = $state('');
	let dropAt = $state<{ target: string; side: Side } | undefined>();
	function edge(e: DragEvent, box: HTMLElement): Side {
		const r = box.getBoundingClientRect();
		const x = (e.clientX - r.left) / r.width;
		const y = (e.clientY - r.top) / r.height;
		const near = Math.min(x, 1 - x, y, 1 - y);
		return near === x ? 'left' : near === 1 - x ? 'right' : near === y ? 'top' : 'bottom';
	}
	function over(e: DragEvent, t: Tab, target: string) {
		if (!dragging || dragging === t.key) return;
		e.preventDefault();
		dropAt = { target, side: edge(e, e.currentTarget as HTMLElement) };
	}
	function drop(e: DragEvent) {
		e.preventDefault();
		if (dragging && dropAt) joinTab(dragging, dropAt.target, dropAt.side);
		dragging = '';
		dropAt = undefined;
	}
	const DROP: Record<Side, string> = { left: 'inset-y-0 left-0 w-1/2', right: 'inset-y-0 right-0 w-1/2', top: 'inset-x-0 top-0 h-1/2', bottom: 'inset-x-0 bottom-0 h-1/2' };

	/** Drags a group's divider: the first side's share, between a tenth and nine tenths. */
	function resize(e: PointerEvent, n: Split) {
		const box = (e.currentTarget as HTMLElement).parentElement!.getBoundingClientRect();
		const move = (m: PointerEvent) => {
			const r = n.dir === 'row' ? (m.clientX - box.left) / box.width : (m.clientY - box.top) / box.height;
			n.ratio = Math.min(0.9, Math.max(0.1, r));
		};
		const up = () => {
			removeEventListener('pointermove', move);
			removeEventListener('pointerup', up);
			saveConsole();
		};
		addEventListener('pointermove', move);
		addEventListener('pointerup', up);
	}
	function focusPane(t: Tab, id: string) {
		const real = dock.tabs.find((tab) => tab.key === t.key);
		if (!real || real.focus === id) return;
		real.focus = id;
		saveConsole();
	}
</script>

<!-- A session's own actions, in its pane's header. -->
{#snippet actions(s: TerminalSession)}
	{#if s.state}
		<span class="mr-auto text-muted-foreground">{stateLabel(s)}</span>
		{#if s.purpose === 'review' || s.purpose === 'council'}
			{#if isLive(s)}<button type="button" class={btn('ghost')} disabled={busy} onclick={() => act(() => terminal.cancelSession({ id: s.id }))}>Stop</button>{/if}
		{:else}
			<StartGoal {s} {act} disabled={busy} />
			{#if s.state === 'running'}<button type="button" class={btn('ghost')} disabled={busy} onclick={() => act(() => terminal.pauseSession({ id: s.id }))}>Pause</button>
				<button type="button" class={btn('ghost')} title="Ends the CLI and reopens the same conversation. A group it builds stays as it is." disabled={busy} onclick={() => act(() => terminal.restartSession({ id: s.id }))}>Restart</button>{/if}
			{#if s.state === 'paused' || s.state === 'awaiting' || s.resumable}<button type="button" class={btn('ghost')} disabled={busy} onclick={() => act(() => terminal.resumeSession({ id: s.id }))}>Resume</button>{/if}
			{#if s.purpose === 'repo'}<Checkbox class="gap-1.5" title="Anvil types one line into the session when its group's CI, AI review or PR changes" checked={s.notify} disabled={busy} onchange={(on: boolean) => act(() => terminal.setSessionNotify({ id: s.id, on }))}>PR updates</Checkbox>{/if}
			{#if isLive(s)}<CancelSession {s} {act} variant="ghost" disabled={busy} />{/if}
		{/if}
		{#if s.canClose}<button type="button" class={btn('primary')} disabled={busy} onclick={() => act(() => terminal.closeSession({ id: s.id }))}>Close</button>{/if}
	{:else}
		<span class="mr-auto min-w-0 truncate font-mono text-[11px] text-muted-foreground">{s.cwd}</span>
		{#if s.running}<button type="button" class={btn('ghost')} disabled={busy} onclick={() => act(() => terminal.stopTerminal({ id: s.id }))}>Stop</button>{/if}
	{/if}
	<a class={iconBtn} href="{resolve('/local/terminal')}?id={encodeURIComponent(s.id)}" aria-label="Session page" title="The session on its own page"><Icon name="external" size={14} /></a>
{/snippet}

<!-- A pane's zoom and own-tab actions, for a session or the Search pane. -->
{#snippet paneButtons(t: Tab, id: string, name: string)}
	<button
		type="button"
		class={iconBtn}
		aria-label="{zoomOf(t) === id ? 'Restore the group' : 'Zoom'}: {name}"
		aria-pressed={zoomOf(t) === id}
		title={zoomOf(t) === id ? 'Show the whole group again' : 'Fill the console with this pane'}
		onclick={() => zoom(t, id)}><Icon name={zoomOf(t) === id ? 'minimize' : 'maximize'} size={13} /></button
	>
	<button type="button" class={iconBtn} aria-label="Own tab: {name}" title="Take it out of the group, into a tab of its own" onclick={() => separate(id)}><Icon name="close" size={13} /></button>
{/snippet}

<!-- A tab's layout: one pane, or a group split in two, each side a layout again. -->
{#snippet layout(t: Tab, n: Node, shown: boolean)}
	{#if isPane(n)}
		{@const id = paneId(n)}
		{@const s = n.kind === 'session' ? byId.get(n.session) : undefined}
		<section
			class="relative flex min-h-0 min-w-0 flex-1 flex-col {!isPane(t.root) && t.focus === id ? 'shadow-[inset_0_2px_0_var(--primary)]' : ''}"
			aria-label={isSearchPane(n) ? 'Search pane' : isPairPane(n) ? 'Pair pane' : s ? sessionName(s) : 'Starting'}
			data-testid="console-pane"
			onfocusin={() => focusPane(t, id)}
			onpointerdown={() => focusPane(t, id)}
			ondragover={(e) => over(e, t, id)}
			ondragleave={() => (dropAt = undefined)}
			ondrop={drop}
		>
			{#key id}
				{#if isSearchPane(n)}
					<div class="flex h-[29px] min-w-0 flex-none items-center gap-2 overflow-x-auto border-b border-[var(--ds-line)] px-2 text-[length:var(--type-control)] [scrollbar-width:none] [&>*]:shrink-0">
						<span class="min-w-0 truncate font-semibold">Search</span>
						{#if !isPane(t.root)}
							<div class="ml-auto flex items-center gap-1">{@render paneButtons(t, id, 'Search')}</div>
						{/if}
					</div>
					<SearchPane paneKey={n.key} />
				{:else if isPairPane(n)}
					<div class="flex h-[29px] min-w-0 flex-none items-center gap-2 overflow-x-auto border-b border-[var(--ds-line)] px-2 text-[length:var(--type-control)] [scrollbar-width:none] [&>*]:shrink-0">
						<span class="min-w-0 truncate font-semibold">Pair</span>
						{#if !isPane(t.root)}
							<div class="ml-auto flex items-center gap-1">{@render paneButtons(t, id, 'Pair')}</div>
						{/if}
					</div>
					<PairPane repo={n.key} />
				{:else if s}
					<!-- A long title or cwd truncates so the buttons are always shown; the header scrolls only when the pane cannot fit even them. -->
					<div class="flex h-[29px] min-w-0 flex-none items-center gap-2 overflow-x-auto border-b border-[var(--ds-line)] px-2 text-[length:var(--type-control)] [scrollbar-width:none] [&>*]:shrink-0 [&>.truncate]:shrink">
						{#if !isPane(t.root)}
							<span class="min-w-0 truncate font-semibold" data-testid="pane-title" title={sessionName(s)}>{sessionName(s)}</span>
							<span class="flex-none font-mono text-[11px] text-muted-foreground">{purposeOf(s)}</span>
						{/if}
						{@render actions(s)}
						{#if !isPane(t.root)}{@render paneButtons(t, s.id, sessionName(s))}{/if}
					</div>
					{#if s.state === 'crashing'}
						<p role="alert" class="flex-none border-b border-[var(--ds-line)] bg-[color-mix(in_oklab,var(--ds-warning)_12%,transparent)] px-3 py-2 text-[length:var(--type-control)] text-[var(--ds-warning)]">
							{kindLabel(s.kind)} keeps exiting{s.exitCode ? ` (exit ${s.exitCode})` : ''}; Anvil keeps restarting it. Check its command in Settings › Terminals, or Cancel it.
						</p>
					{/if}
					{#if s.running}
						<Terminal id={s.id} flush {shown} />
					{:else if s.state === 'waiting'}
						<p class="flex-none px-3 py-2 text-[length:var(--type-control)] text-muted-foreground" role="status">It starts at its turn.</p>
					{:else}
						<!-- No process to attach to: its last screen. A Resume draws a new terminal, which connects; the old one had given up. -->
						<p class="flex-none border-b border-[var(--ds-line)] px-3 py-2 text-[length:var(--type-control)] text-muted-foreground" role="status">
							{s.state === 'paused' ? 'Paused.' : s.state === 'awaiting' ? (s.waking ? 'Waiting to wake.' : 'Done for now: waiting on its pull request. Anvil wakes it when the pull request needs a fix.') : 'Not running.'}
							{#if s.goalId}<a class="underline underline-offset-2 hover:text-foreground" href="{resolve('/local/goal')}?id={encodeURIComponent(s.goalId)}">Open the goal and its pull request</a>.{/if}
							Its last screen:
						</p>
						<pre class="min-h-0 flex-1 overflow-auto bg-black p-2 font-code text-[13px] text-white" data-testid="last-screen">{s.lastScreen}</pre>
					{/if}
					<SessionPanels id={s.id} {s} below />
				{:else}
					<p class="p-4 text-[length:var(--type-control)] text-muted-foreground">Starting…</p>
				{/if}
			{/key}
			{#if dropAt?.target === id}<div class="pointer-events-none absolute rounded-sm bg-primary/20 ring-2 ring-primary {DROP[dropAt.side]}"></div>{/if}
		</section>
	{:else}
		{@const z = zoomOf(t)}
		{@const inA = !z || paneIdsOf(n.a).includes(z)}
		{@const inB = !z || paneIdsOf(n.b).includes(z)}
		<div class="flex min-h-0 min-w-0 flex-1 {n.dir === 'row' ? 'flex-row' : 'flex-col'}" data-testid="console-split" data-dir={n.dir}>
			<div class="flex min-h-0 min-w-0 {inA ? '' : 'hidden'}" style:flex={inB ? `${n.ratio} 1 0%` : '1 1 0%'}>{@render layout(t, n.a, shown && inA)}</div>
			<div
				class="flex-none bg-border hover:bg-primary {z ? 'hidden' : ''} {n.dir === 'row' ? 'w-1 cursor-col-resize' : 'h-1 cursor-row-resize'}"
				role="separator"
				aria-orientation={n.dir === 'row' ? 'vertical' : 'horizontal'}
				title="Drag to resize"
				onpointerdown={(e) => resize(e, n)}
			></div>
			<div class="flex min-h-0 min-w-0 {inB ? '' : 'hidden'}" style:flex={inA ? `${1 - n.ratio} 1 0%` : '1 1 0%'}>{@render layout(t, n.b, shown && inB)}</div>
		</div>
	{/if}
{/snippet}

<!-- The page's repository session (one per CLI), the other ways to start one, and Add repository. -->
{#snippet caption(text: string, hint?: string)}
	<h3 class="text-[12px] font-medium text-muted-foreground" title={hint}>{text}</h3>
{/snippet}

<!-- The page's repository session, a row per CLI (Show, Resume or Start), its repository picker; Add repository. -->
{#snippet repository()}
	<section class="flex flex-col" aria-label="Repository session">
		<div class="flex min-h-8 items-center gap-2 border-b border-[var(--ds-line)] pb-2">
			{@render caption('Repository session', "It runs your own setup with Anvil's tools, and drives the repository's goals and groups itself.")}
			{#if repos.length > 1 || !path}
				<div class="ml-auto w-48">
					<SelectField
						compact
						ariaLabel="Repository"
						value={path}
						options={[...(path ? [] : [{ value: '', label: 'Choose…' }]), ...repos.map((r) => ({ value: r, label: folderName(r), title: r }))]}
						onchange={(v: string) => onpick(v)}
					/>
				</div>
			{/if}
		</div>
		{#if unadded}
			<div class="flex flex-col gap-2 pt-2">
				<p class="text-[length:var(--type-control)]">{unadded} isn't added on this machine.</p>
				<label class="flex flex-col gap-1 text-[length:var(--type-control)]">
					<span class="text-muted-foreground">Repository folder</span>
					<input class="rounded border bg-card px-1" bind:value={addFolder} placeholder="Its folder on this machine" />
				</label>
				<div class="flex gap-2">
					<button type="button" class={btn('primary')} disabled={busy || !addFolder.trim()} onclick={() => add(addFolder.trim())}>Add repository</button>
					<button type="button" class={btn()} disabled={busy} onclick={choose}>Choose…</button>
				</div>
			</div>
		{:else if path}
			<ul class="m-0 list-none p-0">
				{#each perKind as k (k.kind)}
					{@const s = k.session}
					<li class="flex min-h-13 items-center gap-3 border-b border-[var(--ds-line)] text-[length:var(--type-control)] last:border-b-0">
						<span class="size-[7px] flex-none rounded-full {s?.state === 'crashing' ? 'bg-[var(--ds-warning)]' : s && isLive(s) ? 'bg-[var(--ds-success)]' : s ? 'border border-[var(--ds-meta)]' : 'bg-[var(--ds-line)]'}"></span>
						<span class="font-medium">{k.label}</span>
						<span class="mr-auto text-muted-foreground"
							>{#if s && isLive(s)}{stateLabel(s)}{:else if s}ended{#if s.endedAt}&nbsp;{short(Date.now() - Date.parse(s.endedAt))} ago{/if}{:else}not started{/if}</span
						>
						{#if s && isLive(s)}
							<button type="button" class={btn('ghost')} aria-label="Show the {k.label} session" onclick={() => showInDock(s.id)}>Show</button>
						{:else if s}
							<button type="button" class={btn('primary')} disabled={busy} onclick={() => resume(s.id)}>Resume</button>
						{:else}
							{#if k.kind === 'pi'}<PiModel label="pi session's model" bind:value={repoModel} disabled={busy} />{/if}
							<button type="button" class={btn('ghost')} aria-label="Start with {k.label}" disabled={busy} onclick={() => start(k.kind)}>Start</button>
						{/if}
					</li>
				{/each}
			</ul>
		{:else}
			<p class="pt-2 text-[length:var(--type-control)] text-muted-foreground">Choose a repository for its session.</p>
		{/if}
	</section>
{/snippet}

<SidePanel title="Console" widthKey="anvil.repoPanel.width" closeLabel="Collapse" testid="repo-side-panel" flush expanded={dock.expanded} onclose={oncollapse}>
	{#snippet heading()}
		<button
			bind:this={switcher}
			type="button"
			class="flex h-[26px] max-w-[50%] min-w-0 items-center gap-2 rounded-[var(--ds-radius)] border border-border px-2 text-left hover:bg-muted"
			aria-haspopup="menu"
			aria-expanded={listing}
			aria-label="Switch session"
			onclick={() => (listing = !listing)}
		>
			<span class="size-[7px] flex-none rounded-full {(focused || focusedSearch || focusedPair) && showingTabs ? 'bg-[var(--ds-success)]' : 'bg-[var(--ds-meta)]'}"></span>
			<span class="min-w-0 truncate font-semibold">{title}</span>
			{#if focused && showingTabs}<span class="flex-none font-mono text-[11px] text-muted-foreground">{purposeOf(focused)}</span>{/if}
			{#if waiting}<span class="size-[7px] flex-none rounded-full bg-[var(--ds-warning)]" title="Another session wants you"></span>{/if}
			<span class="ml-auto flex-none text-muted-foreground" aria-hidden="true">▾</span>
		</button>
		<Menu bind:open={listing} anchor={switcher} align="start" matchWidth {items} />
		<button type="button" class={iconBtn} aria-label="New session" title="New session" aria-pressed={dock.adding === 'tab'} onclick={() => (dock.adding = dock.adding === 'tab' ? false : 'tab')}><Icon name="plus" size={15} /></button>
		{#each [{ side: 'right', icon: 'split-right', label: 'Split right' }, { side: 'bottom', icon: 'split-down', label: 'Split down' }] as const as b (b.side)}
			<button
				bind:this={splitAnchor[b.side]}
				type="button"
				class={iconBtn}
				aria-label={b.label}
				title="{b.label}: a running session or a new one joins the shown tab"
				aria-haspopup="menu"
				aria-expanded={splitting === b.side}
				disabled={!active || !showingTabs}
				onclick={() => (splitting = splitting === b.side ? false : b.side)}><Icon name={b.icon} size={15} /></button
			>
			<Menu
				bind:open={() => splitting === b.side, (o) => (splitting = o ? b.side : splitting === b.side ? false : splitting)}
				anchor={splitAnchor[b.side]}
				align="end"
				items={splitItems(b.side)}
				onSelect={() => (splitting = false)}
			/>
		{/each}
		{#if grouped && showingTabs}
			<button type="button" class={btn('ghost')} aria-label="Unsplit the group" title="Each session in a tab of its own again" onclick={unsplit}>Unsplit</button>
		{/if}
		<button
			type="button"
			class={iconBtn}
			aria-label={dock.expanded ? 'Restore the console' : 'Expand the console'}
			title={dock.expanded ? 'Beside the page again' : 'Over the whole page'}
			onclick={() => setExpanded(!dock.expanded)}><Icon name={dock.expanded ? 'minimize' : 'maximize'} size={15} /></button
		>
	{/snippet}
	{#snippet trailing()}
		{#if dock.all && !dock.adding && visible.some(dismissable)}
			<button type="button" class="{btn('ghost')}" disabled={busy} title="Remove every ended session from the list" onclick={() => act(() => dismissEnded(visible))}
				>Dismiss ended ({visible.filter(dismissable).length})</button
			>
		{/if}
	{/snippet}
	{#snippet header()}
		{#if shownTabs.length}
			<div class="{tabs} -mx-2.5" role="tablist" aria-label="Running sessions">
				{#each shownTabs as t (t.key)}
					{@const wants = sessionsOf(t.root).some((id) => byId.get(id)?.attention)}
					{@const held = sessionsOf(t.root).some((id) => byId.get(id)?.heldSinceMs)}
					<button
						type="button"
						class="{tabItem} {dragging === t.key ? 'opacity-50' : ''}"
						role="tab"
						aria-selected={showingTabs && dock.active === t.key}
						title={tabTitle(t)}
						draggable="true"
						ondragstart={(e) => {
							dragging = t.key;
							e.dataTransfer?.setData('text/plain', tabName(t));
						}}
						ondragend={() => {
							dragging = '';
							dropAt = undefined;
						}}
						onclick={() => {
							dock.adding = false;
							dock.all = false;
							dock.active = t.key;
							saveConsole();
						}}
					>
						{#if wants}<span class="size-[7px] flex-none rounded-full bg-[var(--ds-warning)]" title="Wants you"></span>{/if}
						{#if !isPane(t.root)}<Icon name={t.root.dir === 'row' ? 'split-right' : 'split-down'} size={12} />{/if}
						<span class="max-w-[22ch] truncate">{tabName(t)}</span>
						<!-- Words, not the dot: the app shows no tooltip to tell the two apart. -->
						{#if held}<span class="flex-none text-[12px] text-[var(--ds-warning)]" title="Anvil's messages wait: the prompt holds unsent text">messages wait</span>{/if}
					</button>
				{/each}
			</div>
		{/if}
	{/snippet}
	<div class="flex min-h-0 flex-1 flex-col" data-testid="repo-panel">
		<!-- Over every view: while the helper is another Anvil's, every tab's session looks ended. -->
		{#if sessions.problem}
			<div role="alert" class="flex flex-none items-center gap-2 border-b border-[var(--ds-line)] px-3 py-2 font-sans text-[12px] text-[var(--ds-warning)]">
				<span class="mr-auto">{sessions.problem}</span>
				<button type="button" class={btn()} disabled={busy} onclick={() => act(() => terminal.restartTerminalHelper({}))}>Restart helper</button>
			</div>
		{/if}
		{#if dock.all && !dock.adding}
			<TerminalList list={visible} />
		{:else if !dock.open && (dock.adding || !shownTabs.length)}
			<!-- Collapsed, the New session view keeps nothing worth drawing: its editor would load on every page. -->
		{:else if dock.adding || !shownTabs.length}
			<div class="flex flex-col gap-7 overflow-auto pt-4 pr-3 pb-4 pl-4">
				{#if dock.adding !== 'right' && dock.adding !== 'bottom' && assistant()}{@render repository()}{/if}
				<section class="flex flex-col gap-2" aria-label="Another session">
				<div class="flex min-h-8 items-center border-b border-[var(--ds-line)] pb-1">
					{@render caption(dock.adding === 'right' || dock.adding === 'bottom' ? `New session, ${dock.adding === 'right' ? 'beside' : 'below'} the shown one` : 'New session')}
				</div>
				<!-- The page's folder or repository; on a page about none (Local), the folder of the session shown. -->
				{#if folder || path || focused?.cwd}
					<NewTerminal cwd={folder || path || focused?.cwd || ''} onstarted={started} oncancel={dock.adding ? () => (dock.adding = false) : undefined} />
				{:else}
					<p class="text-[length:var(--type-control)] text-muted-foreground">Choose a repository first: a new session starts in its folder.</p>
				{/if}
				</section>
			</div>
		{/if}
		<!-- The shown tab stays drawn while New session or the list covers it, and while the console is folded or expanded:
		     none of those redraws its terminals. -->
		{#if active}
			{#key active.key}
				<div class="min-h-0 flex-1 flex-col {showingTabs ? 'flex' : 'hidden'}" role="tabpanel" aria-label={tabName(active)}>
					{@render layout(active, active.root, showingTabs && dock.open)}
				</div>
			{/key}
		{/if}
		{#if error}<p role="alert" class="px-4 text-[var(--ds-danger)]">{error}</p>{/if}
	</div>
</SidePanel>
