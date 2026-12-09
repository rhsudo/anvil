<!--
	The repository's session, beside every page (goal "One session per repository"): the agent session that drives
	this repository's goals and groups itself, one per CLI (Claude Code, pi); with both, a picker chooses which shows. The layout says which repository the page is about; pages without one
	keep the last, with a picker. Its terminal stays connected while the repository stays the same. No session: Start
	(Claude Code or pi). Ended: Resume. A PR whose repository isn't added: Add repository. Proposals and the full
	controls open on the session's own page (Expand).
-->
<script lang="ts">
	import { resolve } from '$app/paths';
	import { ConnectError } from '@connectrpc/connect';
	import { btn } from '@anvil/design-system';
	import { local, terminal } from './api.ts';
	import Terminal from './Terminal.svelte';
	import GroupSteps from './GroupSteps.svelte';
	import SidePanel from './SidePanel.svelte';
	import { folderName, sessions } from './terminals.svelte.ts';

	let {
		path,
		unadded,
		repos,
		onpick,
		oncollapse
	}: { path: string; unadded: string; repos: string[]; onpick: (path: string) => void; oncollapse: () => void } = $props();

	const KINDS = [
		{ kind: 'claude', label: 'Claude Code' },
		{ kind: 'pi', label: 'pi' }
	];
	const isLive = (s: { state: string }) => s.state === 'running' || s.state === 'paused' || s.state === 'crashing';
	// Newest first. Each CLI's session: its live one, else its newest ended one (Resume reopens it).
	const mine = $derived(sessions.list.filter((s) => s.purpose === 'repo' && s.cwd === path));
	const perKind = $derived(
		KINDS.map((k) => {
			const of = mine.filter((s) => s.kind === k.kind);
			return { ...k, session: of.find(isLive) ?? of[0] };
		}).filter((k) => k.session)
	);
	const missing = $derived(KINDS.filter((k) => !perKind.some((p) => p.kind === k.kind)));
	// The reader's pick per repository, for this page's life; else a live one, else the newest ended.
	let picked = $state<Record<string, string>>({});
	const shown = $derived(
		perKind.find((k) => k.kind === picked[path]) ?? perKind.find((k) => isLive(k.session)) ?? perKind.find((k) => k.session === mine[0])
	);
	const live = $derived(shown && isLive(shown.session) ? shown.session : undefined);
	const ended = $derived(live ? undefined : shown?.session);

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
			picked[path] = kind;
		});
	let folder = $state('');
	const add = (path: string) => act(async () => path && onpick((await local.addRepo({ path })).path));
	const choose = () => act(async () => add((await local.pickFolder({})).path));
</script>

<SidePanel title={path ? `Repository: ${folderName(path)}` : 'Repository session'} widthKey="anvil.repoPanel.width" closeLabel="Collapse" testid="repo-side-panel" onclose={oncollapse}>
	{#snippet header()}
		{#if repos.length > 1 || !path}
			<label class="flex items-center gap-2 text-[length:var(--type-control)]">
				<span class="text-muted-foreground">Repository</span>
				<select class="min-w-0 flex-1 rounded border bg-card px-1" value={path} onchange={(e) => onpick(e.currentTarget.value)} aria-label="Repository">
					{#if !path}<option value="">Choose…</option>{/if}
					{#each repos as r (r)}<option value={r}>{folderName(r)}</option>{/each}
				</select>
			</label>
		{/if}
		{#if perKind.length > 1 || (perKind.length && missing.length)}
			<div class="flex items-center gap-2 text-[length:var(--type-control)]">
				{#if perKind.length > 1}
					<div class="flex gap-1" role="group" aria-label="Session">
						{#each perKind as k (k.kind)}
							<button type="button" class={btn(k.kind === shown?.kind ? 'primary' : 'ghost')} aria-pressed={k.kind === shown?.kind} onclick={() => (picked[path] = k.kind)}>{k.label}</button>
						{/each}
					</div>
				{/if}
				{#each missing as k (k.kind)}
					<button type="button" class="{btn('ghost')} ml-auto" disabled={busy} onclick={() => start(k.kind)}>Start with {k.label}</button>
				{/each}
			</div>
		{/if}
		{#if live}
			<div class="flex items-center gap-2 text-[length:var(--type-control)]">
				<span class="text-muted-foreground">{live.state}</span>
				{#if live.state === 'running'}<button type="button" class={btn('ghost')} disabled={busy} onclick={() => act(() => terminal.pauseSession({ id: live.id }))}>Pause</button>{/if}
				{#if live.state === 'paused'}<button type="button" class={btn('ghost')} disabled={busy} onclick={() => act(() => terminal.resumeSession({ id: live.id }))}>Resume</button>{/if}
				<label class="flex items-center gap-1" title="Anvil types one line into the session when its group's CI, AI review or PR changes"><input type="checkbox" checked={live.notify} disabled={busy} onchange={(e) => act(() => terminal.setSessionNotify({ id: live.id, on: e.currentTarget.checked }))} /> PR updates</label>
				<button type="button" class={btn('ghost')} disabled={busy} onclick={() => act(() => terminal.cancelSession({ id: live.id }))}>Cancel</button>
				{#if live.canClose}<button type="button" class={btn('primary')} disabled={busy} onclick={() => act(() => terminal.closeSession({ id: live.id }))}>Close</button>{/if}
				<a class="{btn('ghost')} ml-auto" href="{resolve('/local/terminal')}?id={encodeURIComponent(live.id)}">Expand</a>
			</div>
		{/if}
	{/snippet}
	<div class="flex min-h-0 flex-1 flex-col gap-2" data-testid="repo-panel">
		{#if unadded}
			<p class="text-[length:var(--type-control)]">{unadded} isn't added on this machine.</p>
			<label class="flex flex-col gap-1 text-[length:var(--type-control)]">
				<span class="text-muted-foreground">Repository folder</span>
				<input class="rounded border bg-card px-1" bind:value={folder} placeholder="Its folder on this machine" />
			</label>
			<div class="flex gap-2">
				<button type="button" class={btn('primary')} disabled={busy || !folder.trim()} onclick={() => add(folder.trim())}>Add repository</button>
				<button type="button" class={btn()} disabled={busy} onclick={choose}>Choose…</button>
			</div>
		{:else if !path}
			<p class="text-[length:var(--type-control)] text-muted-foreground">Choose a repository for its session.</p>
		{:else if live?.running}
			{#key live.id}<Terminal id={live.id} />{/key}
			{#if live.steps.length}
				<div class="max-h-[40%] overflow-auto rounded-md border bg-card p-2" aria-label="Steps">
					<GroupSteps goalId={live.goalId} steps={live.steps} running />
				</div>
			{/if}
		{:else if live}
			<p class="text-[length:var(--type-control)] text-muted-foreground">The session is {live.state}.</p>
		{:else if ended}
			<p class="text-[length:var(--type-control)] text-muted-foreground">This repository's session has ended.</p>
			<button type="button" class={btn('primary')} disabled={busy} onclick={() => act(() => terminal.resumeSession({ id: ended.id }))}>Resume</button>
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
