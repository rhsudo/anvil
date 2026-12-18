<!--
	One issue (goals/new-issue, goals/workflow-in-app): the issue, its type and state, Save or File on Forgejo while it
	can be, and one timeline: each proposal with your decision and feedback, the conversation read from the session's
	transcript, every recorded change with who made it, and the comments. It follows the issue live (WatchIssue).
	Close needs evidence, Park a reason; Archive hides it from the lists and keeps it. Copy as Markdown copies the
	whole record. A saved issue can be set up as a goal (goals/group-sessions), and links to its goals.
-->
<script lang="ts">
	import { page } from '$app/state';
	import { resolve } from '$app/paths';
	import { ConnectError } from '@connectrpc/connect';
	import { showInDock } from '#lib/terminals.svelte.ts';
	import { goal, issue as issues, settings, work } from '#lib/api.ts';
	import { agentKey, agentLabel, type AgentLike } from '#lib/agents.ts';
	import { WorkState } from '../../../client/anvil/v1/work_pb.ts';
	import type { Goal } from '../../../client/anvil/v1/goal_pb.ts';
	import IssueActions from '#lib/IssueActions.svelte';
	import IssueState from '#lib/IssueState.svelte';
	import Stats from '#lib/Stats.svelte';
	import { compact } from '#lib/duration.ts';
	import { btn, input, SelectField, SplitButton, tag, toneText, Toolbar } from '@anvil/design-system';
	import Editor from '#lib/Editor.svelte';
	import { fences } from '#lib/diagrams/fences.ts';
	import type { GetIssueResponse, Issue, IssueEvent } from '../../../client/anvil/v1/issue_pb.ts';

	const id = $derived(page.url.searchParams.get('id') ?? '');
	let got = $state<GetIssueResponse>();
	let error = $state('');
	let streamError = $state('');

	let goals = $state<Goal[]>([]);
	let starting = $state(false);

	// The issue as the server last sent it, again after every recorded change (from this page or any other).
	$effect(() => {
		if (!id) return;
		const stop = new AbortController();
		void (async () => {
			while (!stop.signal.aborted) {
				try {
					for await (const r of issues.watchIssue({ id }, { signal: stop.signal })) {
						got = r.issue;
						streamError = '';
						goals = (await goal.listGoals({})).goals.filter((g) => g.issueId === id);
					}
				} catch (e) {
					if (stop.signal.aborted) return;
					streamError = ConnectError.from(e).rawMessage;
					await new Promise((r) => setTimeout(r, 2000));
				}
			}
		})();
		return () => stop.abort();
	});

	/** An event's snapshot: an object, a plain value (a type), or null. */
	const value = (json: string): unknown => JSON.parse(json || 'null');
	const fields = (json: string) => (value(json) ?? {}) as Record<string, unknown>;
	/** A snapshot's field as text: strings and numbers only. */
	const text = (v: unknown) => (typeof v === 'string' || typeof v === 'number' ? String(v) : '');
	const words = (v: unknown) => text(v).replaceAll('_', ' ');
	const who = (e: IssueEvent) => (e.actor === 'reader' ? 'You' : e.actor === 'session' ? `Session ${e.actorRef.slice(0, 8)}` : e.actorRef);

	type Entry =
		| { kind: 'proposal'; at: number; n: number; html: string; decision: string; feedback: string; by: string }
		| { kind: 'conversation'; at: number; html: string }
		| { kind: 'event'; at: number; by: string; text: string; body: string };

	/** One event in words: what changed, and the text it carries (a comment, a reason, evidence). */
	function describe(e: IssueEvent): { text: string; body: string } {
		const [from, to] = [fields(e.fromJson), fields(e.toJson)];
		switch (e.action) {
			case 'state': {
				const ev = to.evidence as { kind?: string; text?: string } | undefined;
				const why = ev ? `Evidence (${ev.kind}): ${ev.text}` : to.reason ? `Reason: ${text(to.reason)}` : '';
				return { text: `${words(from.state)} → ${words(to.state)}${to.goal ? ', with its goal' : ''}`, body: why };
			}
			case 'comment':
				return { text: 'commented', body: text(to.body) };
			case 'ready':
				return { text: value(e.toJson) === true ? 'marked it ready for work' : 'marked it not ready', body: '' };
			case 'type':
				return { text: `type ${words(value(e.fromJson))} → ${words(value(e.toJson))}`, body: '' };
			case 'saved':
				return { text: 'saved it: open', body: '' };
			case 'filed':
				if (to.itsaplan) return { text: `${to.from ? 'took it from' : 'filed it on'} itsaplan: ${text(to.itsaplan)}`, body: '' };
				return { text: 'filed it on Forgejo', body: text(to.url) };
			case 'itsaplan':
				return { text: `on itsaplan: ${text(to.made)}`, body: '' };
			case 'lane':
				return { text: `lane ${text(from.lane) || 'none'}, priority ${text(from.priority) || 'none'} → lane ${text(to.lane) || 'none'}, priority ${text(to.priority) || 'none'}`, body: '' };
			case 'conversation':
				return { text: 'read the conversation again', body: '' };
			case 'archived':
				return { text: 'archived it', body: text(to.why) };
			case 'created':
				return { text: `recorded it: ${words(to.type)}, open`, body: text(to.replaces) ? `Was: ${text(to.replaces)}` : '' };
			case 'linked':
				return { text: `linked PR #${text(to.pr)}`, body: text(to.url) };
			default:
				return { text: e.action, body: '' };
		}
	}

	const timeline = $derived.by((): Entry[] => {
		if (!got) return [];
		// A proposal and its decision are one entry, by whoever proposed it.
		const proposedBy = new Map(got.events.filter((e) => e.action === 'proposed').map((e) => [Number(fields(e.toJson).proposal), who(e)]));
		const out: Entry[] = got.stages
			.filter((s) => s.stage === 'proposal')
			.map((s) => {
				const j = fields(s.json);
				return {
					kind: 'proposal',
					at: Number(s.createdMs),
					n: s.n,
					html: s.html,
					decision: words(j.decision ?? 'not decided'),
					feedback: text(j.feedback),
					by: proposedBy.get(s.n) ?? ''
				};
			});
		const talk = got.stages.find((s) => s.stage === 'interview');
		if (talk) out.push({ kind: 'conversation', at: Number(talk.createdMs), html: talk.html });
		for (const e of got.events) {
			if (e.action === 'proposed' || e.action === 'decided') continue;
			out.push({ kind: 'event', at: Number(e.atMs), by: who(e), ...describe(e) });
		}
		return out.sort((a, b) => a.at - b.at);
	});

	// A goal being set up or worked on hides the split button (Anvil refuses a second one).
	const live = $derived(goals.some((g) => ['setup', 'facts_accepted', 'ready'].includes(g.progress)));

	// The split button's choices: set up a goal or one-shot it, with which CLI, and (one-shot only) a PR at start.
	let mode = $state<'setup' | 'oneshot'>('setup');
	let cli = $state<'claude' | 'pi'>('claude');
	let openPr = $state(false);
	const startLabel = $derived(`${mode === 'setup' ? 'Set up goal' : 'One-shot'} with ${cli === 'claude' ? 'Claude Code' : 'pi'}`);
	const chosen = (on: boolean) => (on ? '✓' : undefined);
	const startItems = $derived([
		{ caption: 'Mode' },
		{ label: 'Set up goal', hint: chosen(mode === 'setup'), onselect: () => (mode = 'setup') },
		{ label: 'One-shot', hint: chosen(mode === 'oneshot'), onselect: () => (mode = 'oneshot') },
		{ caption: 'CLI' },
		{ label: 'Claude Code', hint: chosen(cli === 'claude'), onselect: () => (cli = 'claude') },
		{ label: 'pi', hint: chosen(cli === 'pi'), onselect: () => (cli = 'pi') },
		...(mode === 'oneshot' ? [{ separator: true }, { label: 'Open PR at start', hint: openPr ? 'on' : 'off', onselect: () => (openPr = !openPr) }] : [])
	]);

	async function start() {
		starting = true;
		error = '';
		try {
			const r = mode === 'setup' ? await goal.startSetup({ issueId: id, kind: cli }) : await goal.oneShot({ issueId: id, kind: cli, openPr });
			showInDock(r.sessionId);
		} catch (e) {
			error = ConnectError.from(e).rawMessage;
		} finally {
			starting = false;
		}
	}

	// Where this issue is in its repository's work queue: 0 running, 1 next, …; -1 not queued.
	let place = $state(-1);
	let queuedOneShot = $state(false);
	/** "I merge this one": the reader merges its PR, never the point of contact. Set before queueing, or on the item. */
	let readerMerges = $state(false);
	/** The issue's named agent, a copy of one in Settings › Agents: none, the pool's turn picks. */
	let picked = $state<AgentLike>();
	let pool = $state<AgentLike[]>([]);
	void settings.getSettings({}).then(
		(r) => (pool = (r.settings?.agents?.agents ?? []).map((a) => ({ kind: a.kind, model: a.model }))),
		(e) => (error = ConnectError.from(e).rawMessage)
	);
	// The pool's agents, once each, and the pick even when it has left the pool since.
	const agentOptions = $derived(
		[...new Map([...pool, ...(picked ? [picked] : [])].map((a) => [agentKey(a), { value: agentKey(a), label: agentLabel(a) }])).values()]
	);
	async function pickAgent(key: string) {
		picked = key ? [...pool, ...(picked ? [picked] : [])].find((a) => agentKey(a) === key) : undefined;
		if (place < 0) return;
		error = '';
		try {
			await work.setWorkAgent({ issueId: id, agent: picked });
		} catch (err) {
			error = ConnectError.from(err).rawMessage;
		}
	}
	$effect(() => {
		if (!id) return;
		const stop = new AbortController();
		void (async () => {
			try {
				for await (const r of work.watchWork({}, { signal: stop.signal })) {
					const mine = r.repositories.flatMap((repo) => repo.items.filter((i) => i.issueId === id).map((i) => ({ i, at: i.state === WorkState.RUNNING ? 0 : repo.items.filter((x) => x.state === WorkState.QUEUED).indexOf(i) + 1 })));
					place = mine[0]?.at ?? -1;
					queuedOneShot = mine[0]?.i.oneShot ?? false;
					if (mine[0]) {
						readerMerges = mine[0].i.readerMerges;
						const a = mine[0].i.agent;
						picked = a ? { kind: a.kind, model: a.model } : undefined;
					}
				}
			} catch (e) {
				if (!stop.signal.aborted) error = ConnectError.from(e).rawMessage;
			}
		})();
		return () => stop.abort();
	});
	/** The reader's mark: only an issue marked ready for work can be queued. */
	async function markReady(ready: boolean) {
		error = '';
		try {
			await issues.setIssueReady({ id, ready });
		} catch (e) {
			error = ConnectError.from(e).rawMessage;
		}
	}
	async function enqueue(next: boolean, oneShot = false) {
		error = '';
		try {
			await work.addWork({ issueId: id, next, oneShot, readerMerges, agent: picked });
		} catch (e) {
			error = ConnectError.from(e).rawMessage;
		}
	}

	let comment = $state('');
	/** The comment editor opens on request: it takes focus when it mounts, which would scroll the page to it. */
	let commentOpen = $state(false);
	/** Link PR opens its field on request, as + Comment. */
	let linking = $state(false);
	/** A section's header: tinted, with a border under it, as the guide's and the goal's. */
	const bar = 'flex h-11 items-center gap-3 border-b border-border bg-[color-mix(in_oklab,var(--card)_85%,var(--muted))] px-6';
	const row = 'flex h-11 items-center gap-3 px-6';
	const heading = 'm-0 min-w-0 flex-1 text-[15px] font-semibold';
	const caption = 'text-[length:var(--type-control)] text-muted-foreground';
	const pill = 'inline-flex h-[18px] flex-none items-center rounded-[var(--ds-radius)] border border-current/40 px-1.5 font-sans text-[11px] leading-none';
	let commenting = $state(false);
	async function addComment() {
		commenting = true;
		error = '';
		try {
			await issues.addIssueComment({ id, body: comment });
			comment = '';
			commentOpen = false;
		} catch (e) {
			error = ConnectError.from(e).rawMessage;
		} finally {
			commenting = false;
		}
	}

	let prUrl = $state('');
	async function linkPr() {
		error = '';
		try {
			await issues.linkIssuePr({ id, url: prUrl });
			prUrl = '';
			linking = false;
		} catch (e) {
			error = ConnectError.from(e).rawMessage;
		}
	}

	async function archive() {
		error = '';
		try {
			await issues.archiveIssue({ id });
		} catch (e) {
			error = ConnectError.from(e).rawMessage;
		}
	}

	// The window of the desktop app ignores browser downloads, so the markdown goes to the clipboard.
	let copied = $state(false);
	async function copyMarkdown() {
		if (!got?.issue) return;
		try {
			await navigator.clipboard.writeText(got.markdown);
			copied = true;
			setTimeout(() => (copied = false), 1500);
		} catch (e) {
			error = e instanceof Error ? e.message : String(e);
		}
	}
</script>

<svelte:head><title>{got?.issue?.title ?? 'Issue'} · Anvil</title></svelte:head>

<div class="grid h-full min-h-0 grid-cols-[minmax(0,1fr)] grid-rows-[auto_minmax(0,1fr)]">
	<Toolbar title={got?.issue?.title ?? 'Issue'}>
		{#snippet lead()}<a class="whitespace-nowrap font-mono text-[11px] uppercase tracking-[.06em] text-muted-foreground hover:text-foreground" href={resolve('/goals')}>← Goals</a>{/snippet}
		{#if got?.issue}
			{#if !got.issue.archivedMs}<button type="button" class={btn()} onclick={archive}>Archive</button>{/if}
			<button type="button" class={btn()} onclick={copyMarkdown}>{copied ? 'Copied' : 'Copy as Markdown'}</button>
		{/if}
	</Toolbar>
	<div class="min-h-0 overflow-y-auto">
		{#if error}<p role="alert" class="px-6 pt-3 text-[var(--ds-danger)]">{error}</p>{/if}
		{#if streamError}<p role="status" class="px-6 pt-3 text-[length:var(--type-caption)] text-[var(--ds-warning)]">Reconnecting: {streamError}</p>{/if}
		{#if got?.issue}
			{@const i = got.issue}
			<!-- Where the issue stands, as pills: its folder, when it was written, its goals with their states. -->
			<div class="flex flex-wrap items-center gap-1.5 border-b border-border px-6 py-2.5">
				{#if i.key}<span class="{tag} font-mono" title="Anvil's key" data-testid="issue-key">{i.key}</span>{/if}
				{#if i.itsaplanKey}<a class="{tag} font-mono hover:bg-accent" href="{resolve('/itsaplan/issue')}?id={i.itsaplanId}" title="itsaplan's key">itsaplan {i.itsaplanKey}</a>{/if}
				<span class="{tag} font-mono" title="Folder">{i.cwd}</span>
				<span class={tag}>{new Date(Number(i.createdMs)).toLocaleString()}</span>
				{#if i.archivedMs}<span class="{pill} {toneText('muted')}">archived {new Date(Number(i.archivedMs)).toLocaleString()}</span>{/if}
				{#each goals as g (g.id)}
					<!-- A link, and looks it: the brand colour and an arrow, underlined on hover. -->
					<a class="{tag} group/l min-w-0 hover:bg-accent" href="{resolve('/local/goal')}?id={encodeURIComponent(g.id)}" aria-label="Goal: {g.title}"
						><span class="text-muted-foreground">Goal</span><span class="truncate text-[var(--ds-brand)] group-hover/l:underline">{g.title}</span><span class="text-muted-foreground"
							>· {g.progress.replaceAll('_', ' ')}</span
						>{#if compact(g.stats, Date.now())}<span class="text-muted-foreground" data-testid="stats-line">· {compact(g.stats, Date.now())}</span>{/if}<span class="text-[var(--ds-brand)]" aria-hidden="true">→</span></a
					>
				{/each}
			</div>

			<section aria-label="Status" class="border-b border-border/50">
				<div class={bar}><h2 class={heading}>Status</h2></div>
				<div class="flex flex-col gap-2.5 px-6 py-3.5">
					<IssueActions issue={i} onchange={(x: Issue) => { if (got) got.issue = x; }} />
					{#if i.state}<IssueState issue={i} />{/if}
					<!-- The PRs that close the issue when all have merged; + Link PR opens its field below, as Close… does. -->
					<div class="grid grid-cols-[88px_minmax(0,1fr)] items-center gap-x-4" aria-label="Pull requests" role="group">
						<span class="font-mono text-[11px] uppercase tracking-[.06em] text-muted-foreground">PRs</span>
						<ul class="m-0 flex list-none flex-wrap items-center gap-1.5 pl-0">
							{#each got.links as l (l.url)}
								<!-- eslint-disable-next-line svelte/no-navigation-without-resolve -- the PR on Forgejo -->
								<li data-testid="issue-link"><a class="{tag} text-[var(--ds-brand)] hover:bg-accent hover:underline" href={l.url} target="_blank" rel="noreferrer">{l.repo}#{l.number} ↗</a></li>
							{:else}
								<li class={caption}>None linked.</li>
							{/each}
							<li><button type="button" class={btn()} aria-pressed={linking} onclick={() => ((linking = !linking), (prUrl = ''))}>+ Link PR</button></li>
						</ul>
					</div>
					{#if linking}
						<form
							class="grid grid-cols-[88px_minmax(0,1fr)] gap-x-4"
							onsubmit={(e) => {
								e.preventDefault();
								void linkPr();
							}}
						>
							<span></span>
							<div class="flex flex-wrap gap-2">
								<input class="{input} min-w-80 flex-1" aria-label="Pull request url" placeholder="The PR's page on Forgejo. The issue closes when all its PRs have merged." bind:value={prUrl} {@attach (el: HTMLInputElement) => el.focus()} />
								<button type="submit" class={btn('primary')} disabled={!prUrl.trim()}>Link PR</button>
								<button type="button" class={btn('ghost')} onclick={() => ((linking = false), (prUrl = ''))}>Cancel</button>
							</div>
						</form>
					{/if}
					{#if (i.progress === 'saved' || i.progress === 'filed') && (i.state === 'open' || i.state === 'in_progress') && !live}
						<div class="grid grid-cols-[88px_minmax(0,1fr)] items-center gap-x-4">
							<span class="font-mono text-[11px] uppercase tracking-[.06em] text-muted-foreground">Goal</span>
							<div class="w-fit"><SplitButton label={startLabel} items={startItems} disabled={starting} onclick={start} /></div>
						</div>
					{/if}
					{#if (i.progress === 'saved' || i.progress === 'filed') && (i.state === 'open' || i.state === 'in_progress')}
						<div class="grid grid-cols-[88px_minmax(0,1fr)] items-center gap-x-4">
							<span class="font-mono text-[11px] uppercase tracking-[.06em] text-muted-foreground">Queue</span>
							<div class="flex items-center gap-2">
								<!-- A queued item stays queued when its mark is cleared. -->
								{#if !i.ready && place < 0}
									<button type="button" class={btn('secondary')} onclick={() => markReady(true)}>Mark ready for work</button>
								{:else}
									{#if place < 0}
										<button type="button" class={btn('secondary')} onclick={() => enqueue(false)}>Queue</button>
										<button type="button" class={btn('ghost')} onclick={() => enqueue(true)}>Queue next</button>
										<!-- A goal set up already runs as it is when its turn comes. -->
										{#if !live}<button type="button" class={btn('ghost')} title="One group, no interview or facts" onclick={() => enqueue(false, true)}>Queue as one-shot</button>{/if}
									{:else}
										{#if !i.ready}<button type="button" class={btn('secondary')} onclick={() => markReady(true)}>Mark ready for work</button>{/if}
										<a data-testid="queued" class={caption} href={resolve('/work')}>{place === 0 ? 'Running from the work queue' : `Queued: ${place === 1 ? 'next' : `number ${place}`} in its repository`}{queuedOneShot ? ', as a one-shot' : ''}</a>
									{/if}
									<label class="flex items-center gap-1 {caption}" title="You merge its PR, never the point of contact"
										><input
											type="checkbox"
											checked={readerMerges}
											onchange={async (e) => {
												readerMerges = e.currentTarget.checked;
												if (place < 0) return;
												error = '';
												try {
													await work.setWorkMerge({ issueId: id, readerMerges });
												} catch (err) {
													error = ConnectError.from(err).rawMessage;
												}
											}}
										/> I merge this one</label
									>
									<!-- A running item's agent is set; a pool run clears the pick. -->
									<SelectField
										label="Agent"
										layout="row"
										compact
										disabled={place === 0}
										value={picked ? agentKey(picked) : ''}
										options={[{ value: '', label: "The pool's turn" }, ...agentOptions]}
										onchange={pickAgent}
									/>
									{#if i.ready}<button type="button" class={btn('ghost')} title="Only an issue marked ready can be queued" onclick={() => markReady(false)}>Not ready</button>{/if}
								{/if}
							</div>
						</div>
					{/if}
				</div>
				{#if got.stats?.timeline.length}
					<Stats stats={got.stats} tones={{ open: 'muted', in_progress: 'warn', closed: 'open', parked: 'draft' }} words={{ open: 'Open', in_progress: 'In progress', closed: 'Closed', parked: 'Parked' }} />
				{/if}
			</section>

			<section aria-label="Issue" class="border-b border-border/50">
				<div class={bar}><h2 class={heading}>Issue</h2></div>
				<div {@attach fences} class="anvil-markdown px-6 py-4" data-testid="issue-body">
					<!-- eslint-disable-next-line svelte/no-at-html-tags -- rendered and sanitized on the server (anvil_core::markdown) -->
					{@html got.bodyHtml}
				</div>
				{#if i.replaces}<p class="m-0 px-6 pb-3 {caption}" data-testid="issue-replaces">Was: {i.replaces}</p>{/if}
			</section>


			<section aria-label="Timeline">
				<div class={bar}>
					<h2 class={heading}>Timeline <span class="font-mono text-[12px] text-muted-foreground">{timeline.length}</span></h2>
					{#if !commentOpen}<button type="button" class={btn()} onclick={() => (commentOpen = true)}>+ Comment</button>{/if}
				</div>
				<ol class="m-0 list-none pl-0">
					{#each timeline as entry, k (k)}
						<li class="border-b border-border/50" data-testid="timeline-entry">
							{#if entry.kind === 'proposal' || entry.kind === 'conversation'}
								<details class="group/t">
									<summary class="{row} cursor-pointer list-none hover:bg-muted/40 [&::-webkit-details-marker]:hidden">
										<svg class="size-3.5 flex-none -rotate-90 text-muted-foreground group-open/t:rotate-0" viewBox="0 0 16 16" fill="none" stroke="currentColor" stroke-width="1.5" aria-hidden="true"><path d="m4 6 4 4 4-4" /></svg>
										{#if entry.kind === 'proposal'}
											<span class="min-w-0 flex-1 truncate font-medium">Proposal {entry.n}: {entry.decision}</span>
											{#if entry.by}<span class={caption}>{entry.by}</span>{/if}
										{:else}
											<span class="min-w-0 flex-1 font-medium">Conversation</span>
										{/if}
									</summary>
									{#if entry.kind === 'proposal'}
										<div {@attach fences} class="anvil-markdown px-6 pb-3 pl-12">
											<!-- eslint-disable-next-line svelte/no-at-html-tags -- rendered and sanitized on the server (anvil_core::markdown) -->
											{@html entry.html}
										</div>
										{#if entry.feedback}<pre class="mx-6 mb-3 ml-12 whitespace-pre-wrap rounded bg-muted p-2 font-sans" data-testid="feedback">{entry.feedback}</pre>{/if}
									{:else}
										<div {@attach fences} class="anvil-markdown px-6 pb-3 pl-12" data-testid="conversation">
											<!-- eslint-disable-next-line svelte/no-at-html-tags -- rendered and sanitized on the server (anvil_core::markdown) -->
											{@html entry.html}
										</div>
									{/if}
								</details>
							{:else}
								<div class="flex flex-col gap-1 px-6 py-2.5">
									<p class="m-0 text-[length:var(--type-control)]">
										<span class="font-medium">{entry.by}</span>
										{entry.text}
										<span class="text-[length:var(--type-caption)] text-muted-foreground"> · {new Date(entry.at).toLocaleString()}</span>
									</p>
									{#if entry.body}<pre class="m-0 whitespace-pre-wrap font-sans">{entry.body}</pre>{/if}
								</div>
							{/if}
						</li>
					{/each}
				</ol>
				{#if got.issue.sessionId && !got.stages.some((s) => s.stage === 'interview')}
					<p class="m-0 border-b border-border/50 px-6 py-2.5 {caption}">The conversation is read from the session's transcript when the issue is saved.</p>
				{/if}
				{#if commentOpen}
				<form
					class="flex flex-col gap-2 px-6 py-3"
					onsubmit={(e) => {
						e.preventDefault();
						void addComment();
					}}
				>
					<Editor bind:value={comment} label="Comment on the issue" placeholder="Comment (markdown)" />
					<div class="flex gap-2">
						<button type="submit" class={btn('primary')} disabled={commenting || !comment.trim()}>Comment</button>
						<button type="button" class={btn('ghost')} onclick={() => ((commentOpen = false), (comment = ''))}>Cancel</button>
					</div>
				</form>
				{/if}
			</section>
		{/if}
	</div>
</div>
