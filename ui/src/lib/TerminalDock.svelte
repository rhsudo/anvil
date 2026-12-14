<!--
	The terminal dock, beside every page: every session opens here. The switcher in its header lists the running
	sessions (this page's repository first) and marks one that wants the reader; + starts a session in the page's folder.
	With nothing picked it shows the repository's session (goal "One session per repository"): one per CLI (Claude
	Code, pi), a picker when both run. The layout says which repository the page is about; pages without one keep the
	last, with a picker. No session: Start (Claude Code or pi). Ended: Resume. A PR whose repository isn't added: Add
	repository. Proposals and the full controls open on the session's own page (Expand). Tabs under the header reach every
	running session in one click; Split pins the shown session and shows another beside it (side by side in a wide dock,
	stacked in a narrow one).
-->
<script lang="ts">
	import { resolve } from '$app/paths';
	import { ConnectError } from '@connectrpc/connect';
	import { btn, Menu, SelectField, tabItem, tabs, type MenuItemData } from '@anvil/design-system';
	import { local, terminal } from './api.ts';
	import Terminal from './Terminal.svelte';
	import SessionPanels from './SessionPanels.svelte';
	import NewTerminal from './NewTerminal.svelte';
	import SidePanel from './SidePanel.svelte';
	import { dock, folderName, kindLabel, sessionName, sessions, showAllSessions, showInDock, splitDock } from './terminals.svelte.ts';
	import TerminalList from './TerminalList.svelte';
	import type { TerminalSession } from '../client/anvil/v1/terminal_pb.ts';

	let {
		path,
		folder = '',
		unadded,
		repos,
		onpick,
		oncollapse
	}: {
		/** The repository the page is about (else the last one). */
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
	const isLive = (s: { state: string }) => s.state === 'running' || s.state === 'paused' || s.state === 'crashing';
	// The repository's sessions, newest first. Each CLI's: its live one, else its newest ended one (Resume reopens it).
	const mine = $derived(sessions.list.filter((s) => s.purpose === 'repo' && s.cwd === path));
	const perKind = $derived(
		KINDS.map((k) => {
			const of = mine.filter((s) => s.kind === k.kind);
			return { ...k, session: of.find(isLive) ?? of[0] };
		}).filter((k) => k.session)
	);
	const missing = $derived(KINDS.filter((k) => !perKind.some((p) => p.kind === k.kind)));
	// The reader's CLI per repository, for this page's life; else a live one, else the newest ended.
	let pickedKind = $state<Record<string, string>>({});
	const repoShown = $derived(
		perKind.find((k) => k.kind === pickedKind[path]) ?? perKind.find((k) => isLive(k.session)) ?? perKind.find((k) => k.session === mine[0])
	);
	const repoLive = $derived(repoShown && isLive(repoShown.session) ? repoShown.session : undefined);
	const ended = $derived(repoLive ? undefined : repoShown?.session);

	// The session picked in the switcher, while it runs; else the repository's.
	const picked = $derived(dock.all ? undefined : sessions.list.find((s) => s.id === dock.shown && s.running));
	const current = $derived(dock.all ? undefined : (picked ?? repoLive));
	let adding = $state(false);
	function pick(id: string) {
		showInDock(id);
		adding = false;
	}

	// The switcher: this page's sessions first (the repository's own is its first row), then the rest.
	const here = (s: TerminalSession) => [path, folder].some((f) => f && (s.cwd === f || s.worktree === f));
	const PURPOSE: Record<string, string> = { repo: 'repository', issue: 'new issue', setup: 'goal setup', group: 'group' };
	const row = (s: TerminalSession): MenuItemData => ({
		label: `${s.id === current?.id ? '✓ ' : ''}${sessionName(s)}`,
		hint: `${PURPOSE[s.purpose] ?? kindLabel(s.kind)}${s.attention ? ' · wants you' : ''}`,
		onselect: () => pick(s.id)
	});
	const others = $derived(sessions.list.filter((s) => s.running && !mine.includes(s)));
	// The tabs: the repository's live session first (id ''), then this page's other running sessions, then the rest.
	const tabbed = $derived([
		...(repoLive ? [{ id: '', s: repoLive, name: 'Repository' }] : []),
		...[...others.filter(here), ...others.filter((s) => !here(s))].map((s) => ({ id: s.id, s, name: sessionName(s) }))
	]);
	const shownTab = $derived(adding || dock.all ? undefined : picked ? picked.id : '');
	// The session pinned beside the shown one, while it runs and isn't the one shown.
	const pinned = $derived(sessions.list.find((s) => s.id === dock.split && s.running && s.id !== current?.id));
	const split = $derived(!adding && !!current?.running && !!pinned);
	const items = $derived<MenuItemData[]>([
		{ caption: path ? `This repository · ${folderName(path)}` : 'This page' },
		{
			label: `${!picked && !adding && !dock.all ? '✓ ' : ''}Repository session`,
			hint: repoLive ? `${kindLabel(repoLive.kind)}${repoLive.attention ? ' · wants you' : ''}` : 'not running',
			onselect: () => pick('')
		},
		...others.filter(here).map(row),
		...(others.some((s) => !here(s)) ? [{ separator: true }, { caption: 'Elsewhere' }, ...others.filter((s) => !here(s)).map(row)] : []),
		{ separator: true },
		{ label: `${dock.all ? '✓ ' : ''}All sessions, ended ones too`, onselect: showAllSessions }
	]);
	const title = $derived(adding ? 'New session' : dock.all ? 'All sessions' : picked ? sessionName(picked) : path ? `Repository: ${folderName(path)}` : 'Repository session');
	const purpose = $derived(adding || dock.all ? '' : picked ? (PURPOSE[picked.purpose] ?? 'plain') : repoLive ? kindLabel(repoLive.kind) : '');
	// Another session waits for the reader: a dot on the closed switcher.
	const waiting = $derived(sessions.list.some((s) => s.attention && s.id !== current?.id));
	let switcher = $state<HTMLButtonElement>();
	let listing = $state(false);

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
	const start = (kind: string) =>
		act(async () => {
			await terminal.startTerminal({ kind, cwd: path, purpose: 'repo' });
			pickedKind[path] = kind;
			pick('');
		});
	let addFolder = $state('');
	const add = (path: string) => act(async () => path && onpick((await local.addRepo({ path })).path));
	const choose = () => act(async () => add((await local.pickFolder({})).path));
</script>

<!-- A session's own actions: the header's when unsplit, each half's when split. -->
{#snippet actions(s: (typeof sessions.list)[number])}
	{#if s.state}
		<span class="mr-auto text-muted-foreground">{s.state}</span>
		{#if s.state === 'running'}<button type="button" class={btn('ghost')} disabled={busy} onclick={() => act(() => terminal.pauseSession({ id: s.id }))}>Pause</button>{/if}
		{#if s.state === 'paused'}<button type="button" class={btn('ghost')} disabled={busy} onclick={() => act(() => terminal.resumeSession({ id: s.id }))}>Resume</button>{/if}
		{#if s.purpose === 'repo'}<label class="flex items-center gap-1" title="Anvil types one line into the session when its group's CI, AI review or PR changes"><input type="checkbox" checked={s.notify} disabled={busy} onchange={(e) => act(() => terminal.setSessionNotify({ id: s.id, on: e.currentTarget.checked }))} /> PR updates</label>{/if}
		{#if isLive(s)}<button type="button" class={btn('ghost')} disabled={busy} onclick={() => act(() => terminal.cancelSession({ id: s.id }))}>Cancel</button>{/if}
		{#if s.canClose}<button type="button" class={btn('primary')} disabled={busy} onclick={() => act(() => terminal.closeSession({ id: s.id }))}>Close</button>{/if}
	{:else}
		<span class="mr-auto min-w-0 truncate font-mono text-[11px] text-muted-foreground">{s.cwd}</span>
		{#if s.running}<button type="button" class={btn('ghost')} disabled={busy} onclick={() => act(() => terminal.stopTerminal({ id: s.id }))}>Stop</button>{/if}
	{/if}
	<a class={btn('ghost')} href="{resolve('/local/terminal')}?id={encodeURIComponent(s.id)}">Expand</a>
{/snippet}

<SidePanel title="Terminal" widthKey="anvil.repoPanel.width" closeLabel="Collapse" testid="repo-side-panel" flush onclose={oncollapse}>
	{#snippet heading()}
		<button
			bind:this={switcher}
			type="button"
			class="flex h-[26px] min-w-0 flex-1 items-center gap-2 rounded-[var(--ds-radius)] border border-border px-2 text-left hover:bg-muted"
			aria-haspopup="menu"
			aria-expanded={listing}
			aria-label="Switch session"
			onclick={() => (listing = !listing)}
		>
			<span class="size-[7px] flex-none rounded-full {current ? 'bg-[var(--ds-success)]' : 'bg-[var(--ds-meta)]'}"></span>
			<span class="min-w-0 truncate font-semibold">{title}</span>
			{#if purpose}<span class="flex-none font-mono text-[11px] text-muted-foreground">{purpose}</span>{/if}
			{#if waiting}<span class="size-[7px] flex-none rounded-full bg-[var(--ds-warning)]" title="Another session wants you"></span>{/if}
			<span class="ml-auto flex-none text-muted-foreground" aria-hidden="true">▾</span>
		</button>
		<Menu bind:open={listing} anchor={switcher} align="start" matchWidth {items} />
		{#if pinned}
			<button type="button" class={btn('ghost')} aria-pressed="true" aria-label="Unsplit the dock" title="Show one session" onclick={() => splitDock('')}>Unsplit</button>
		{:else if current}
			<button type="button" class={btn('ghost')} aria-label="Split the dock" title="Pin this session, and pick another to show beside it" onclick={() => splitDock(current.id)}>Split</button>
		{/if}
		<button type="button" class={btn('ghost')} aria-label="New session" title="New session" aria-pressed={adding} onclick={() => (adding = !adding)}>+</button>
	{/snippet}
	{#snippet header()}
		{#if tabbed.length > 1}
			<div class="{tabs} -mx-2 overflow-x-auto" role="tablist" aria-label="Running sessions">
				{#each tabbed as t (t.id)}
					<button type="button" class={tabItem} role="tab" aria-selected={shownTab === t.id} title={`${t.name} · ${PURPOSE[t.s.purpose] ?? kindLabel(t.s.kind)}`} onclick={() => pick(t.id)}>
						{#if t.s.attention}<span class="size-[7px] flex-none rounded-full bg-[var(--ds-warning)]" title="Wants you"></span>{/if}
						<span class="max-w-[14ch] truncate">{t.name}</span>
						{#if t.s.id === pinned?.id}<span class="text-muted-foreground" title="Pinned beside">⇆</span>{/if}
					</button>
				{/each}
			</div>
		{/if}
		{#if !adding && !picked && !dock.all}
			{#if repos.length > 1 || !path}
				<div class="flex items-center gap-2 text-[length:var(--type-control)]">
					<span class="text-muted-foreground">Repository</span>
					<div class="min-w-0 flex-1">
						<SelectField
							compact
							ariaLabel="Repository"
							value={path}
							options={[...(path ? [] : [{ value: '', label: 'Choose…' }]), ...repos.map((r) => ({ value: r, label: folderName(r), title: r }))]}
							onchange={(v: string) => onpick(v)}
						/>
					</div>
				</div>
			{/if}
			<!-- The other CLI's Start sits here beside a live session; with none live, beside Resume below. -->
			{#if perKind.length > 1 || (repoLive && missing.length)}
				<div class="flex items-center gap-2 text-[length:var(--type-control)]">
					{#if perKind.length > 1}
						<div class="flex gap-1" role="group" aria-label="Session">
							{#each perKind as k (k.kind)}
								<button type="button" class={btn(k.kind === repoShown?.kind ? 'primary' : 'ghost')} aria-pressed={k.kind === repoShown?.kind} onclick={() => (pickedKind[path] = k.kind)}>{k.label}</button>
							{/each}
						</div>
					{/if}
					{#each repoLive ? missing : [] as k (k.kind)}
						<button type="button" class="{btn('ghost')} ml-auto" disabled={busy} onclick={() => start(k.kind)}>Start with {k.label}</button>
					{/each}
				</div>
			{/if}
		{/if}
		<!-- Split: each half has its own actions row instead. -->
		{#if current && !adding && !split}
			<!-- 25px and the divider: Local's pane title rows (its ghost buttons overhang the row unseen). -->
			<div class="flex h-[25px] items-center gap-2 text-[length:var(--type-control)]">
				{@render actions(current)}
			</div>
		{/if}
	{/snippet}
	<div class="flex min-h-0 flex-1 flex-col gap-2 {(current?.running || dock.all) && !adding ? '' : 'pr-2 pb-4 pl-4'}" data-testid="repo-panel">
		{#if dock.all && !adding}
			<TerminalList />
		{:else if adding}
			<!-- The page's folder or repository; on a page about none (Local), the folder of the session shown. -->
			{#if folder || path || current?.cwd}
				<NewTerminal cwd={folder || path || current?.cwd || ''} onstarted={pick} oncancel={() => (adding = false)} />
			{:else}
				<p class="text-[length:var(--type-control)] text-muted-foreground">Choose a repository first: a new session starts in its folder.</p>
			{/if}
		{:else if current?.running && pinned}
			<!-- Split: side by side once the dock is wide enough for two terminals, else one above the other. -->
			<div class="@container flex min-h-0 flex-1 flex-col">
				<div class="flex min-h-0 flex-1 flex-col gap-2 @[760px]:flex-row" data-testid="dock-split">
					{#each [pinned, current] as s (s.id)}
						<section class="flex min-h-0 min-w-0 flex-1 flex-col border-border not-first:border-t @[760px]:not-first:border-t-0 @[760px]:not-first:border-l" aria-label={sessionName(s)}>
							<div class="flex h-[25px] items-center gap-2 px-2 text-[length:var(--type-control)]">
								<span class="min-w-0 truncate font-semibold">{sessionName(s)}</span>
								<span class="font-mono text-[11px] text-muted-foreground">{PURPOSE[s.purpose] ?? kindLabel(s.kind)}</span>
								{@render actions(s)}
							</div>
							{#key s.id}<Terminal id={s.id} flush />{/key}
							<SessionPanels id={s.id} {s} below />
						</section>
					{/each}
				</div>
			</div>
		{:else if current?.running}
			{#key current.id}<Terminal id={current.id} flush />{/key}
			<SessionPanels id={current.id} s={current} below />
		{:else if unadded}
			<p class="text-[length:var(--type-control)]">{unadded} isn't added on this machine.</p>
			<label class="flex flex-col gap-1 text-[length:var(--type-control)]">
				<span class="text-muted-foreground">Repository folder</span>
				<input class="rounded border bg-card px-1" bind:value={addFolder} placeholder="Its folder on this machine" />
			</label>
			<div class="flex gap-2">
				<button type="button" class={btn('primary')} disabled={busy || !addFolder.trim()} onclick={() => add(addFolder.trim())}>Add repository</button>
				<button type="button" class={btn()} disabled={busy} onclick={choose}>Choose…</button>
			</div>
		{:else if !path}
			<p class="text-[length:var(--type-control)] text-muted-foreground">Choose a repository for its session.</p>
		{:else if current}
			<p class="text-[length:var(--type-control)] text-muted-foreground">The session is {current.state}.</p>
		{:else if ended}
			<p class="text-[length:var(--type-control)] text-muted-foreground">This repository's {kindLabel(ended.kind)} session has ended.</p>
			<div class="flex gap-2">
				<button type="button" class={btn('primary')} disabled={busy} onclick={() => act(() => terminal.resumeSession({ id: ended.id }))}>Resume</button>
				{#each missing as k (k.kind)}
					<button type="button" class={btn()} disabled={busy} onclick={() => start(k.kind)}>Start with {k.label}</button>
				{/each}
			</div>
		{:else}
			<p class="text-[length:var(--type-control)] text-muted-foreground">
				No session for this repository. It runs your own setup with Anvil's tools, and drives the repository's goals and groups itself.
			</p>
			<div class="flex gap-2">
				<button type="button" class={btn('primary')} disabled={busy} onclick={() => start('claude')}>Start with Claude Code</button>
				<button type="button" class={btn()} disabled={busy} onclick={() => start('pi')}>Start with pi</button>
			</div>
		{/if}
		{#if error}<p role="alert" class="text-[var(--ds-danger)]">{error}</p>{/if}
	</div>
</SidePanel>
