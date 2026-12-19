<!--
	The work queue: the issues the reader queued, per repository, in order. Its order is the priority: while the reader has
	a repository's queue started, an agent takes its first queued issue when its running one is done (the runner).
	Queuing is not the go-ahead: Start is. Stop starts nothing new, and Stop after the current goal stops once the running
	item is done; a running goal carries on either way. Queue and Queue next are on an issue's page; here they move and
	leave. A running item stays until its goal is done or ended.
-->
<script lang="ts">
	import { onMount, tick } from 'svelte';
	import { create } from '@bufbuild/protobuf';
	import { resolve } from '$app/paths';
	import { page } from '$app/state';
	import { ConnectError } from '@connectrpc/connect';
	import { Banner, Button, EmptyState, IconButton, Toolbar, tag } from '@anvil/design-system';
	import { local, work } from '#lib/api.ts';
	import { agentLabel } from '#lib/agents.ts';
	import { byTitle, endedLabel, inboxQuery } from '#lib/since.ts';
	import { assistant } from '#lib/mode.svelte.ts';
	import { prHref, prLabel } from '#lib/prLinks.ts';
	import { folderName, kindLabel, sessionName, sessions } from '#lib/terminals.svelte.ts';
	import { SincePrState, WorkControl, WorkState, WorkStatusKind, type GetSinceReportResponse, WorkRepositorySchema, type Orchestration, type WorkRepository, type WorkStatus } from '../../client/anvil/v1/work_pb.ts';

	let watched = $state<WorkRepository[]>([]);
	let orchestrations = $state<Orchestration[]>([]);
	// The server's status for a repository the stream doesn't list (nothing queued).
	let idle = $state<WorkStatus>();
	// Every added repository gets a section, so Orchestrate is there while its queue is empty (WatchWork sends only
	// repositories with queued work). Read once. (Not every folder an issue names: an old issue filed from a goal's
	// worktree named that worktree, a second, empty "anvil".)
	let issueRepos = $state<string[]>();
	let loaded = $state(false);
	let error = $state('');
	onMount(() => {
		local.getLocal({}).then(
			(r) => (issueRepos = r.repos.map((x) => x.path)),
			(e) => (error = ConnectError.from(e).rawMessage)
		);
	});
	const repositories = $derived.by(() => {
		const have = new Set(watched.map((r) => r.cwd));
		const more = [...new Set([...(issueRepos ?? []), ...orchestrations.map((o) => o.cwd)])]
			.filter((cwd) => !have.has(cwd))
			.map((cwd) => create(WorkRepositorySchema, { cwd, name: folderName(cwd), control: WorkControl.STOPPED, status: idle }));
		return [...watched, ...more].sort((a, b) => a.cwd.localeCompare(b.cwd));
	});
	// A hold is a warning; a running, stopped or empty queue a quiet fact.
	const statusTone = (k: WorkStatusKind): 'warn' | 'info' | 'muted' =>
		k === WorkStatusKind.RUNNING ? 'info' : k === WorkStatusKind.IDLE || k === WorkStatusKind.STOPPED || k === WorkStatusKind.BETWEEN ? 'muted' : 'warn';
	const orchestration = (cwd: string) => orchestrations.find((o) => o.cwd === cwd);
	// A link to a repository's section (#its path, from the Goals page) arrives before it is drawn: scroll there once,
	// after both lists, so no section drawn later pushes it out of view.
	let jumped = false;
	$effect(() => {
		if (!loaded || !issueRepos || jumped || !page.url.hash) return;
		jumped = true;
		const id = decodeURIComponent(page.url.hash.slice(1));
		void tick().then(() => document.getElementById(id)?.scrollIntoView());
	});

	$effect(() => {
		const stop = new AbortController();
		void (async () => {
			while (!stop.signal.aborted) {
				try {
					for await (const r of work.watchWork({}, { signal: stop.signal })) {
						watched = r.repositories;
						orchestrations = r.orchestrations;
						idle = r.idle;
						loaded = true;
						error = '';
					}
				} catch (e) {
					if (stop.signal.aborted) return;
					error = ConnectError.from(e).rawMessage;
					await new Promise((r) => setTimeout(r, 2000));
				}
			}
		})();
		return () => stop.abort();
	});

	// "Since you left": what happened since the reader last opened this page (a day back the first time), from Anvil's
	// ledger. This visit is the next one's start.
	const SEEN = 'anvil.work.seen';
	const since = Number(localStorage.getItem(SEEN)) || Date.now() - 24 * 3600_000;
	localStorage.setItem(SEEN, String(Date.now()));
	let report = $state<GetSinceReportResponse>();
	$effect(() => {
		void repositories; // again whenever the queue changes
		void work.getSinceReport({ sinceMs: BigInt(since) }).then(
			(r) => (report = r),
			(e) => (error = ConnectError.from(e).rawMessage)
		);
	});
	const when = (ms: bigint) => new Date(Number(ms)).toLocaleString();
	const rows = $derived(report ? report.items.length + report.decisions.length + report.waits.length : 0);
	const prWord = { [SincePrState.OPEN]: 'open', [SincePrState.MERGED]: 'merged', [SincePrState.CLOSED]: 'closed' } as Record<number, string>;

	async function act(call: () => Promise<unknown>) {
		error = '';
		try {
			await call();
		} catch (e) {
			error = ConnectError.from(e).rawMessage;
		}
	}
	const controlWord = { [WorkControl.STARTED]: 'Started', [WorkControl.STOPPING]: 'Stopping after the current goal' } as Record<number, string>;
	const controls = [
		[WorkControl.STARTED, 'Start'],
		[WorkControl.STOPPED, 'Stop'],
		[WorkControl.STOPPING, 'Stop after the current goal']
	] as const;
	const AHEAD: Record<string, string> = { setup: 'setting up', facts_accepted: 'facts accepted' };
	/** The queued items only: `to` counts among them (the running one is first and stays). */
	const queuedOf = (r: WorkRepository) => r.items.filter((i) => i.state === WorkState.QUEUED);
</script>

<!-- Its own scroll area: a long queue scrolls under the toolbar, never under the status bar. -->
<div class="grid h-full min-h-0 grid-cols-[minmax(0,1fr)] grid-rows-[auto_auto_minmax(0,1fr)]">
<Toolbar title="Work queue" />
<div>{#if error}<Banner tone="danger">{error}</Banner>{/if}</div>
<div class="min-h-0 overflow-auto"><div class="flex flex-col gap-6 p-6">
	{#if report}
		<section aria-label="Since you left" class="rounded-[var(--ds-radius)] border border-border px-4 py-3">
			<!-- A long report starts folded, with its counts. -->
			<details open={rows <= 8} class="flex flex-col gap-2">
				<summary class="cursor-pointer">
					<h2 class="m-0 inline text-[15px] font-semibold">Since you left</h2>
					<span class="text-[length:var(--type-control)] text-muted-foreground">
						· {new Date(since).toLocaleString()} · {report.items.length} ran · {report.decisions.length} decided · {report.waits.length} waiting</span
					>
				</summary>
				{#if !rows}
					<p class="m-0 text-muted-foreground">Nothing ran and nothing waits on you.</p>
				{/if}
				{#if report.items.length}
					<ul class="m-0 mt-2 flex list-none flex-col gap-1 p-0" aria-label="What ran">
						<!-- A lane's item has no issue: it is its goal. -->
						{#each report.items as item (item.issueId || item.goalId)}
							<li data-testid="since-item" class="flex items-center gap-2">
								{#if item.issueId}<a class="min-w-0 truncate" href="{resolve('/local/issue')}?id={item.issueId}">{item.title}</a>{:else if assistant()}<a class="min-w-0 truncate" href="{resolve('/local/goal')}?id={item.goalId}">{item.title}</a>{:else}<span class="min-w-0 truncate">{item.title}</span>{/if}
								<span class={tag}>{item.state === WorkState.RUNNING ? 'running' : endedLabel(item.ended)}</span>
								<!-- eslint-disable-next-line svelte/no-navigation-without-resolve -- the PR on Forgejo -->
								{#if item.prUrl}<a class="shrink-0" href={prHref(item.prUrl, resolve('/local/pr'))}>{prLabel(item.prUrl)} {prWord[item.prState] ?? ''}</a>{:else}<span class="shrink-0 text-muted-foreground">no PR</span>{/if}
								<span class="shrink-0 text-[length:var(--type-control)] text-muted-foreground">{when(item.atMs)}</span>
							</li>
						{/each}
					</ul>
				{/if}
				<!-- What the point of contact decided is an agent's: Quiet mode hides it (kept, and back in Assistant mode). -->
				{#if report.decisions.length && assistant()}
					<h3 class="m-0 mt-2 text-[13px] font-semibold">Decided for you</h3>
					{#each byTitle(report.decisions) as [title, list] (title)}
						<div data-testid="since-decisions" class="flex flex-col">
							<span class="truncate">{title}</span>
							{#each list as d, i (i)}
								<!-- One line each; its reason opens below it. -->
								<details data-testid="since-decision" class="pl-4">
									<summary class="cursor-pointer text-muted-foreground">
										{d.what} <span class="text-[length:var(--type-control)]">· {when(d.atMs)}</span>
									</summary>
									{#if d.reason}<p class="m-0 pl-4 text-muted-foreground">{d.reason}</p>{/if}
								</details>
							{/each}
						</div>
					{/each}
				{/if}
				{#if report.waits.length}
					<h3 class="m-0 mt-2 text-[13px] font-semibold">Waits on you</h3>
					<ul class="m-0 flex list-none flex-col gap-1 p-0">
						{#each report.waits as w, i (i)}
							<li data-testid="since-wait" class="flex items-center gap-2">
								<a class="min-w-0 truncate" href="{resolve('/inbox')}?{inboxQuery(w.open)}">{w.title}</a>
								<span class={tag}>{w.kind}</span>
							</li>
						{/each}
					</ul>
				{/if}
			</details>
		</section>
	{/if}
	{#if loaded && !repositories.length}
		<EmptyState
			title="Nothing queued"
			text={assistant() ? "Queue an issue from its page, then Start its repository's queue: an agent takes each repository's next one in turn." : 'Queue an issue from its page: the queue keeps its order.'}
		/>
	{/if}
	{#each repositories as r (r.cwd)}
		{@const queued = queuedOf(r)}
		{@const o = orchestration(r.cwd)}
		{@const contact = o && sessions.list.find((s) => s.id === o.sessionId)}
		<section id={r.cwd} aria-label={r.name} data-testid="work-repository" class="flex flex-col rounded-[var(--ds-radius)] border border-border">
			<div class="flex items-center gap-2 border-b border-border px-4 py-2">
				<h2 class="m-0 min-w-0 flex-1 truncate text-[15px] font-semibold" title={r.cwd}>{r.name}</h2>
				<!-- Quiet mode: the queue is a list to order by hand; what runs it (and its budget) is an agent's. -->
				{#if assistant()}
				{#if r.prLimit > 0}<span class="font-mono text-[12px] text-muted-foreground" data-testid="open-prs">{r.openPrs} of {r.prLimit} PRs open</span>{/if}
				<!-- No control set is Stopped. -->
				<span class={tag} data-testid="work-control">{controlWord[r.control] ?? 'Stopped'}</span>
				{#each controls as [control, label] (control)}
					<Button disabled={(r.control || WorkControl.STOPPED) === control} onclick={() => act(() => work.setWorkControl({ cwd: r.cwd, control }))}>{label}</Button>
				{/each}
				{#if o}
					<span class="font-mono text-[12px] text-muted-foreground" data-testid="orchestrating">Orchestrating</span>
					{#if contact}<span class={tag} data-testid="contact-agent">{kindLabel(contact.kind)}</span>{/if}
					<a class="text-[length:var(--type-control)] underline-offset-2 hover:underline" data-testid="contact-session" href="{resolve('/local/terminal')}?id={encodeURIComponent(o.sessionId)}">{contact ? sessionName(contact) : 'its session'}</a>
					<Button title="Stops adding issues and stops the queue after the current goal; nothing queued is removed" onclick={() => act(() => work.setOrchestration({ cwd: r.cwd, on: false }))}>Stop orchestrating</Button>
				{:else}
					<Button title="Starts the queue; your point of contact's session keeps the 3 most important issues queued and fields their questions, in inbox threads" onclick={() => act(() => work.setOrchestration({ cwd: r.cwd, on: true }))}>Orchestrate</Button>
				{/if}
				{/if}
			</div>
			<!-- What the queue is doing, or why its head isn't starting: the runner's word, every pass. -->
			{#if r.status}
				{@const st = r.status}
				<div data-testid="work-status" class="border-b border-border">
					<Banner tone={statusTone(st.kind)}>
						<span>{st.text}</span>
						<!-- eslint-disable-next-line svelte/no-navigation-without-resolve -- main's commit on Forgejo, not an app route -->
						{#if st.url}<a class="underline-offset-2 hover:underline" href={st.url} target="_blank" rel="noreferrer">main's run</a>{/if}
						{#if st.issueId}<a class="underline-offset-2 hover:underline" href="{resolve('/local/issue')}?id={encodeURIComponent(st.issueId)}">its fix</a>{/if}
						<!-- eslint-disable-next-line svelte/no-navigation-without-resolve -- a PR on Forgejo, or the resolved Local PR page -->
						{#each st.prUrls as url (url)}<a class="underline-offset-2 hover:underline" href={prHref(url, resolve('/local/pr'))}>{prLabel(url)}</a>{/each}
						{#if st.goalId}<a class="underline-offset-2 hover:underline" href="{resolve('/local/goal')}?id={encodeURIComponent(st.goalId)}">Goal</a>{/if}
						{#if st.sessionId}<a class="underline-offset-2 hover:underline" href="{resolve('/local/terminal')}?id={encodeURIComponent(st.sessionId)}">Session</a>{/if}
					</Banner>
				</div>
			{/if}
			<ol class="m-0 list-none p-0">
				{#each r.items as item (item.issueId || `lane-${item.laneId}`)}
					{@const at = queued.indexOf(item)}
					{@const which = item.laneId ? { laneId: item.laneId } : { issueId: item.issueId }}
					<li data-testid="work-item" class="flex h-10 items-center gap-3 border-b border-border/50 px-4 last:border-b-0">
						<span class="w-6 text-right font-mono text-[11px] text-muted-foreground">{item.state === WorkState.RUNNING ? '▶' : at + 1}</span>
						{#if item.laneId}
							<a class="min-w-0 flex-1 truncate" href="{resolve('/lane')}?id={item.laneId}">{item.title}</a>
							<span class={tag} title="A lane's goal: its plan's groups finish the lane's issues">lane</span>
						{:else}
							<a class="min-w-0 flex-1 truncate" href="{resolve('/local/issue')}?id={item.issueId}">{item.title}</a>
						{/if}
						{#if item.automated}<span class={tag} data-testid="work-automated" title="Anvil made this issue">automated</span>{/if}
						{#if item.key}<span class="font-mono text-[11px] text-muted-foreground">{item.key}</span>{/if}
						{#if item.agent && assistant()}<span class={tag} data-testid="work-agent" title="Its named agent">{agentLabel(item.agent)}</span>{/if}
						{#if item.state === WorkState.RUNNING}
							{#if assistant()}<span class={tag}>running</span>{/if}
							{#if item.goalId && assistant()}<a class="text-[length:var(--type-control)]" href="{resolve('/local/goal')}?id={item.goalId}">Goal</a>{/if}
						{:else}
							<!-- Its goal set up ahead of its turn: its setup runs, or its facts wait for the turn. -->
							{#if item.goalProgress in AHEAD && assistant()}
								<span class={tag}>{AHEAD[item.goalProgress]}</span>
								<a class="text-[length:var(--type-control)]" href="{resolve('/local/goal')}?id={item.goalId}">Goal</a>
							{/if}
							<IconButton icon="arrow-up" label="Move {item.title} up" disabled={at === 0} onclick={() => act(() => work.moveWork({ ...which, to: at - 1 }))} />
							<IconButton icon="arrow-down" label="Move {item.title} down" disabled={at === queued.length - 1} onclick={() => act(() => work.moveWork({ ...which, to: at + 1 }))} />
							<IconButton icon="trash" label="Remove {item.title} from the queue" onclick={() => act(() => work.removeWork(which))} />
						{/if}
					</li>
				{/each}
			</ol>
		</section>
	{/each}
</div>
</div>
</div>
