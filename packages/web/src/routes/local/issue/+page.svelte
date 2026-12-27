<!--
	One issue (goals/new-issue, goals/workflow-in-app): the issue, its type and state, Save while it
	can be, and one timeline: each proposal with your decision and feedback, the conversation read from the session's
	transcript, every recorded change with who made it, and the comments. It follows the issue live (WatchIssue).
	Close needs evidence, Park a reason; Archive hides it from the lists and keeps it. Copy as Markdown copies the
	whole record. A saved issue can be set up as a goal (goals/group-sessions), and links to its goals.
-->
<script lang="ts">
	import Title from '#lib/Title.svelte';
	import { page } from '$app/state';
	import { resolve } from '$app/paths';
	import { ConnectError } from '@connectrpc/connect';
	import { showInDock } from '#lib/terminals.svelte.ts';
	import { goal, issue as issues, local, settings, work } from '#lib/api.ts';
	import { issuePrHref } from '#lib/prLinks.ts';
	import { prParams } from '#lib/links.ts';
	import type { LocalPrItem } from '../../../client/anvil/v1/local_pb.ts';
	import { agentKey, agentLabel, type AgentLike } from '#lib/agents.ts';
	import { WorkState } from '../../../client/anvil/v1/work_pb.ts';
	import type { Goal } from '../../../client/anvil/v1/goal_pb.ts';
	import IssueActions from '#lib/IssueActions.svelte';
	import IssueEdit from '#lib/IssueEdit.svelte';
	import IssueState from '#lib/IssueState.svelte';
	import PiModel from '#lib/PiModel.svelte';
	import Stats from '#lib/Stats.svelte';
	import { goalWords } from '#lib/board.ts';
	import { compact, short } from '#lib/duration.ts';
	import { btn, Checkbox, Copyable, Icon, IconButton, input, PanelSection, PRTabs, SelectField, SplitButton, tag, toneText, toolbar, toolbarSpacer, type IconName, type Tone } from '@anvil/design-system';
	import BackLink from '#lib/BackLink.svelte';
	import Editor from '#lib/Editor.svelte';
	import { fences } from '#lib/diagrams/fences.ts';
	import { IssueGrooming, TicketDecision, type GetIssueResponse, type Issue, type IssueEvent } from '../../../client/anvil/v1/issue_pb.ts';
	import { assistant } from '#lib/mode.svelte.ts';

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
	/** The point of contact's decision on an automated ticket, as its `triage` event names it. */
	const TRIAGED: Record<string, string> = {
		block: 'blocked it: the queue holds until main is green',
		defer: 'deferred it: the queue runs past its red commit',
		fix: 'asked you to groom it'
	};
	/** How the reader groomed it, as its `ready` event names it. */
	const GROOMED_BY: Record<string, string> = { created: 'created it', approved: 'approved its proposal', lane_priority: 'set its lane and priority' };
	const GROOMED: Record<number, string> = {
		[IssueGrooming.CREATED]: 'you created it',
		[IssueGrooming.APPROVED]: 'you approved its proposal',
		[IssueGrooming.LANE_PRIORITY]: 'you set its lane and priority',
		[IssueGrooming.MARKED]: 'you marked it ready'
	};
	const fields = (json: string) => (value(json) ?? {}) as Record<string, unknown>;
	/** A snapshot's field as text: strings and numbers only. */
	const text = (v: unknown) => (typeof v === 'string' || typeof v === 'number' ? String(v) : '');
	const words = (v: unknown) => text(v).replaceAll('_', ' ');
	const who = (e: IssueEvent) => (e.actor === 'reader' ? 'You' : e.actor === 'session' ? `Session ${e.actorRef.slice(0, 8)}` : e.actorRef);

	type Entry =
		| { kind: 'proposal'; at: number; n: number; html: string; markdown: string; decision: string; feedback: string; by: string }
		| { kind: 'conversation'; at: number; html: string; markdown: string }
		| { kind: 'event'; at: number; by: string; action: string; text: string; body: string; html: string };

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
			case 'ready': {
				// `{ready, how}` since grooming was recorded; a plain true/false before.
				const on = value(e.toJson) === true || to.ready === true;
				const how = GROOMED_BY[text(to.how)];
				return { text: on ? `marked it ready for work${how ? `: ${how}` : ''}` : 'marked it not ready', body: '' };
			}
			case 'triage':
				return { text: TRIAGED[text(to.decision)] ?? `decided it: ${text(to.decision)}`, body: '' };
			case 'type':
				return { text: `type ${words(value(e.fromJson))} → ${words(value(e.toJson))}`, body: '' };
			case 'edited': {
				const wording = (v: Record<string, unknown>) => ['title', 'body'].filter((k) => k in v).map((k) => text(v[k]) || '(empty)').join('\n\n');
				return { text: `changed the ${['title', 'body'].filter((k) => k in to).join(' and ').replace('body', 'text')}`, body: `Was:\n${wording(from)}\n\nNow:\n${wording(to)}` };
			}
			case 'saved':
				return { text: 'saved it: open', body: '' };
			case 'filed':
				if (to.itsaplan) return { text: `${to.from ? 'took it from' : 'filed it on'} itsaplan: ${text(to.itsaplan)}`, body: '' };
				return { text: 'filed it on Forgejo', body: text(to.url) };
			case 'itsaplan':
				return { text: `on itsaplan: ${text(to.made)}`, body: '' };
			case 'lane':
				return { text: `lane ${text(from.lane) || 'none'}, priority ${text(from.priority) || 'none'} → lane ${text(to.lane) || 'none'}, priority ${text(to.priority) || 'none'}`, body: '' };
			case 'milestone':
				return { text: `milestone ${text(from.milestone) || 'none'} → ${text(to.milestone) || 'none'}`, body: '' };
			case 'conversation':
				return { text: 'read the conversation again', body: '' };
			case 'archived':
				return { text: 'archived it', body: text(to.why) };
			case 'created':
				return { text: `recorded it: ${words(to.type)}, open`, body: text(to.replaces) ? `Was: ${text(to.replaces)}` : '' };
			case 'unqueued':
				return { text: 'unqueued', body: to.reason ? `Reason: ${text(to.reason)}` : '' };
			case 'merge_mark':
				return { text: to.readerMerges === true ? 'will merge its PR' : 'left its merge to the point of contact', body: '' };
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
					markdown: s.markdown,
					decision: words(j.decision ?? 'not decided'),
					feedback: text(j.feedback),
					by: proposedBy.get(s.n) ?? ''
				};
			});
		const talk = got.stages.find((s) => s.stage === 'interview');
		if (talk) out.push({ kind: 'conversation', at: Number(talk.createdMs), html: talk.html, markdown: talk.markdown });
		for (const e of got.events) {
			if (e.action === 'proposed' || e.action === 'decided') continue;
			out.push({ kind: 'event', at: Number(e.atMs), by: who(e), action: e.action, html: e.bodyHtml, ...describe(e) });
		}
		return out.sort((a, b) => a.at - b.at);
	});

	// A goal being set up or worked on hides the split button (Anvil refuses a second one).
	const live = $derived(goals.some((g) => ['setup', 'ready'].includes(g.progress)));
	// The work queue takes a goal whose plan the reader approved, or a bug or a correction as a one-shot.
	const approved = $derived(goals.some((g) => g.progress === 'ready'));
	const startable = $derived(!!got?.issue && (got.issue.progress === 'saved' || got.issue.progress === 'filed') && (got.issue.state === 'open' || got.issue.state === 'in_progress') && !live);

	const oneShots = $derived(got?.issue?.type === 'bug' || got?.issue?.type === 'correction');

	// The split button's choices: set up a goal or one-shot it, with which CLI, and (one-shot only) a PR at start. A
	// bug never gets a goal.
	let picks = $state<'setup' | 'oneshot'>('setup');
	const mode = $derived(got?.issue?.type === 'bug' ? 'oneshot' : picks);
	let cli = $state<'claude' | 'pi'>('claude');
	let piModel = $state('');
	let openPr = $state(false);
	const startLabel = $derived(`${mode === 'setup' ? 'Set up goal' : 'One-shot'} with ${cli === 'claude' ? 'Claude Code' : 'pi'}`);
	const chosen = (on: boolean) => (on ? '✓' : undefined);
	const startItems = $derived([
		{ caption: 'Mode' },
		...(got?.issue?.type === 'bug' ? [] : [{ label: 'Set up goal', hint: chosen(mode === 'setup'), onselect: () => (picks = 'setup') }]),
		{ label: 'One-shot', hint: chosen(mode === 'oneshot'), onselect: () => (picks = 'oneshot') },
		{ caption: 'CLI' },
		{ label: 'Claude Code', hint: chosen(cli === 'claude'), onselect: () => (cli = 'claude') },
		{ label: 'pi', hint: chosen(cli === 'pi'), onselect: () => (cli = 'pi') },
		...(mode === 'oneshot' ? [{ separator: true }, { label: 'Open PR at start', hint: openPr ? 'on' : 'off', onselect: () => (openPr = !openPr) }] : [])
	]);

	async function start() {
		starting = true;
		error = '';
		try {
			const model = cli === 'pi' ? piModel : '';
			const r = mode === 'setup' ? await goal.startSetup({ issueId: id, kind: cli, model }) : await goal.oneShot({ issueId: id, kind: cli, model, openPr });
			showInDock(r.sessionId);
		} catch (e) {
			error = ConnectError.from(e).rawMessage;
		} finally {
			starting = false;
		}
	}

	// Start work by hand: a worktree on a new branch, a shell there (shown in the dock), the issue in progress.
	const workable = $derived(!!got?.issue && (got.issue.progress === 'saved' || got.issue.progress === 'filed') && (got.issue.state === 'open' || got.issue.state === 'in_progress'));
	let working = $state(false);
	async function startWork() {
		working = true;
		error = '';
		try {
			const r = await issues.startWork({ id });
			showInDock(r.sessionId);
		} catch (e) {
			error = ConnectError.from(e).rawMessage;
		} finally {
			working = false;
		}
	}

	// Where this issue is in its repository's work queue: 0 running, 1 next, …; -1 not queued.
	let place = $state(-1);
	let queuedOneShot = $state(false);
	/** The goal its running item works on. */
	let runningGoal = $state('');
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
					runningGoal = place === 0 ? (mine[0]?.i.goalId ?? '') : '';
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

	/** The issue whose title and text are being edited: another one never opens in its editor. */
	let editing = $state('');
	let comment = $state('');
	/** The comment editor opens on request: it takes focus when it mounts, which would scroll the page to it. */
	let commentOpen = $state(false);
	/** Link PR opens its field on request, as + Comment. */
	let linking = $state(false);
	/** A section's header: tinted, with a border under it, as the guide's and the goal's. */
	const caption = 'text-[13px] text-muted-foreground';
	/** A section of the reading column, and of the properties panel: quiet headings, no bands. */
	const sectionHead = 'm-0 text-[13px] font-medium text-muted-foreground';
	const propLabel = 'text-[13px] text-muted-foreground';

	/** Activity's filter: everything, the comments alone, or the recorded changes. */
	let view = $state('all');
	/** A comment's avatar: its author's first letter. */
	const initial = (by: string) => by.charAt(0).toUpperCase();
	/** A short date and time; the full one is the title. */
	const when = (at: number) => new Date(at).toLocaleString(undefined, { month: 'short', day: 'numeric', hour: 'numeric', minute: '2-digit' });
	const isComment = (e: Entry) => e.kind === 'event' && e.text === 'commented';
	const views = $derived([
		{ id: 'all', label: 'All', count: timeline.length },
		{ id: 'comments', label: 'Comments', count: timeline.filter(isComment).length },
		{ id: 'history', label: 'History', count: timeline.filter((e) => !isComment(e)).length }
	]);
	/** Grouped under the state the issue was in (itsaplan's Status), and newest first; both the reader's choice. */
	let byState = $state(true);
	let newest = $state(true);
	const STATE_WORDS: Record<string, string> = { open: 'Open', in_progress: 'In progress', closed: 'Closed', parked: 'Parked' };
	const STATE_TONES: Record<string, Tone> = { open: 'muted', in_progress: 'warn', closed: 'open', parked: 'draft' };
	const ICONS: Record<string, IconName> = {
		state: 'target',
		ready: 'check',
		type: 'edit',
		edited: 'edit',
		saved: 'plus',
		created: 'plus',
		filed: 'external',
		itsaplan: 'external',
		lane: 'folder',
		milestone: 'folder',
		conversation: 'chat',
		archived: 'archive',
		linked: 'branch',
		queued: 'play',
		merge_mark: 'play'
	};
	type Group = { key: string; state: string; from: number; to: number; entries: Entry[] };
	const groups = $derived.by((): Group[] => {
		const order = <T,>(xs: T[]) => (newest ? [...xs].reverse() : xs);
		const stretches = got?.stats?.timeline ?? [];
		if (!byState || !stretches.length) return [{ key: 'all', state: '', from: 0, to: 0, entries: order(shown) }];
		const out: Group[] = stretches.map((st, k) => ({ key: String(k), state: st.state, from: Number(st.startedMs), to: Number(st.endedMs), entries: [] }));
		// Each entry under the stretch it happened in; one before the first (its proposal) under the first.
		for (const e of shown) out[Math.max(0, out.findLastIndex((g) => g.from <= e.at))].entries.push(e);
		return order(out.filter((g) => g.entries.length).map((g) => ({ ...g, entries: order(g.entries) })));
	});
	const shown = $derived(view === 'all' ? timeline : timeline.filter((e) => isComment(e) === (view === 'comments')));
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
	/** The repository's open Local PRs not linked yet, read when Link PR opens. */
	let localPrs = $state<LocalPrItem[]>([]);
	async function openLinking() {
		linking = !linking;
		prUrl = '';
		localPrs = [];
		if (!linking || !got?.issue) return;
		try {
			const linked = new Set(got.links.map((l) => l.url));
			localPrs = (await local.listLocalPrs({ path: got.issue.cwd })).prs.filter((p) => !linked.has(p.url));
		} catch (e) {
			error = ConnectError.from(e).rawMessage;
		}
	}
	const prPage = (repo: string, n: bigint) => resolve('/pr/[owner]/[repo]/[index]', prParams(repo, n));
	async function linkPr(url = prUrl) {
		error = '';
		try {
			await issues.linkIssuePr({ id, url });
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

<Title page={got?.issue?.title ?? 'Issue'} />

<div class="grid h-full min-h-0 grid-cols-[minmax(0,1fr)] grid-rows-[auto_minmax(0,1fr)]">
	<!-- A breadcrumb bar: the title is the page's own heading, below; the issue's actions at its right. -->
	<div class={toolbar}>
		<BackLink list="/issues" />
		{#if got?.issue?.key}<span class="text-muted-foreground" aria-hidden="true">/</span><span class="font-mono text-[13px]" data-testid="issue-key">{got.issue.key}</span>{/if}
		<span class={toolbarSpacer}></span>
		{#if got?.issue}
			<div class="-mr-1 flex gap-0.5">
				{#if got.issue.state}<IconButton icon="edit" label="Edit" onclick={() => (editing = got?.issue?.id ?? '')} />{/if}
				<IconButton icon="copy" label={copied ? 'Copied' : 'Copy as Markdown'} onclick={copyMarkdown} />
				{#if !got.issue.archivedMs}<IconButton icon="archive" label="Archive" onclick={archive} />{/if}
			</div>
		{/if}
	</div>
	<div class="@container min-h-0 overflow-y-auto">
		{#if error}<p role="alert" class="px-10 pt-3 text-[var(--ds-danger)]">{error}</p>{/if}
		{#if streamError}<p role="status" class="px-10 pt-3 text-[13px] text-[var(--ds-warning)]">Reconnecting: {streamError}</p>{/if}
		{#if got?.issue}
			{@const i = got.issue}
			<!-- itsaplan's issue page: a reading column capped near 100 characters, and the properties in a panel beside it;
			     narrower (a terminal docked beside the page), one column: the issue, its properties, then its activity. -->
			<div class="grid min-h-full grid-cols-1 @3xl:grid-cols-[minmax(0,1fr)_340px] @3xl:grid-rows-[auto_1fr]">
				<div class="min-w-0 px-6 pt-8 pb-9 @3xl:col-start-1 @3xl:row-start-1 @3xl:px-10">
					<div class="mx-auto flex max-w-[760px] flex-col gap-9">
						<header class="flex flex-col gap-2">
							{#if editing === i.id}
								<IssueEdit issue={i} onclose={() => (editing = '')} />
							{:else}
								<h1 class="m-0 text-[24px] font-semibold leading-tight tracking-[-.01em]">{i.title}</h1>
							{/if}
							{#if i.automated}<span class="{tag} self-start" data-testid="issue-automated" title="Anvil made this issue; only you groom it for work">automated</span>{/if}
							{#if i.ticketDecision === TicketDecision.DEFER}<span class="{tag} self-start" data-testid="issue-deferred" title="The point of contact deferred it: the queue runs past its red commit">deferred</span>{/if}
							{#if i.archivedMs}<p class="m-0 {caption}">Archived {new Date(Number(i.archivedMs)).toLocaleString()}</p>{/if}
						</header>

						<section aria-label="Issue">
							{#if editing !== i.id}
								<Copyable text={i.body}>
									<div {@attach fences} class="anvil-markdown text-[15px]" data-testid="issue-body">
										<!-- eslint-disable-next-line svelte/no-at-html-tags -- rendered and sanitized on the server (anvil_core::markdown) -->
										{@html got.bodyHtml}
									</div>
								</Copyable>
							{/if}
							{#if i.replaces}<p class="m-0 mt-3 {caption}" data-testid="issue-replaces">Was: {i.replaces}</p>{/if}
						</section>
					</div>
				</div>

				<aside aria-label="Properties" class="flex flex-col gap-6 border-y border-border px-5 py-5 @3xl:col-start-2 @3xl:row-span-2 @3xl:row-start-1 @3xl:border-y-0 @3xl:border-l">
					<PanelSection title="Properties" id="issue.properties">
						<IssueActions issue={i} onchange={(x: Issue) => { if (got) got.issue = x; }} />
						{#if i.state}<IssueState issue={i} />{/if}
						{#if workable}<button type="button" class="{btn('default')} w-fit" disabled={working} onclick={startWork} title="A worktree on a new branch for this issue, with a shell there">Start work</button>{/if}
					</PanelSection>
					{#if (goals.length || startable) && assistant()}
						<PanelSection title="Goal" id="issue.goal" count={goals.length || undefined}>
							<section aria-label="Goal" class="flex flex-col gap-2">
								{#each goals as g (g.id)}
									<a class="group/l -mx-2 flex min-w-0 flex-col gap-0.5 rounded-[var(--ds-radius)] px-2 py-1.5 hover:bg-accent" href="{resolve('/local/goal')}?id={encodeURIComponent(g.id)}" aria-label="Goal: {g.title}">
										<span class="line-clamp-2 text-[13px] group-hover/l:underline">{g.title}</span>
										<span class={caption}>{goalWords(g.state)}{#if compact(g.stats, Date.now())}&nbsp;·&nbsp;<span data-testid="stats-line">{compact(g.stats, Date.now())}</span>{/if}</span>
									</a>
								{/each}
								{#if startable}
									{#if cli === 'pi'}<PiModel bind:value={piModel} disabled={starting} />{/if}
									<div class="w-fit"><SplitButton label={startLabel} items={startItems} disabled={starting} onclick={start} /></div>
								{/if}
							</section>
						</PanelSection>
					{/if}
					<PanelSection title="Pull requests" id="issue.prs" count={got.links.length || undefined}>
						<!-- The PRs that close the issue when all have merged; + Link PR opens its field below. -->
						<section aria-label="Pull requests" role="group" class="flex flex-col gap-2">
							<ul class="m-0 flex list-none flex-wrap items-center gap-1.5 pl-0">
								{#each got.links as l (l.url)}
									<!-- eslint-disable-next-line svelte/no-navigation-without-resolve -- issuePrHref resolves the route -->
									<li data-testid="issue-link"><a class="{tag} hover:bg-accent hover:underline" href={issuePrHref(l, prPage, resolve('/local/pr'))}>{l.url.startsWith('local:') ? 'Local PR' : l.repo}#{l.number}</a></li>
								{/each}
								<li><button type="button" class={btn('ghost')} aria-pressed={linking} onclick={openLinking}>+ Link PR</button></li>
							</ul>
							{#if linking}
								{#if localPrs.length}
									<ul class="m-0 flex list-none flex-col gap-1 pl-0" aria-label="Open Local PRs">
										{#each localPrs as p (p.url)}
											<li><button type="button" class="{btn('ghost')} w-full justify-start" data-testid="local-pr-choice" onclick={() => linkPr(p.url)}>#{p.number} {p.title} <span class="text-muted-foreground">{p.head}</span></button></li>
										{/each}
									</ul>
								{/if}
								<form
									class="flex flex-wrap gap-2"
									onsubmit={(e) => {
										e.preventDefault();
										void linkPr();
									}}
								>
									<input class="{input} w-full" aria-label="Pull request url" placeholder="A Local PR above, or a PR's page on Forgejo. The issue closes when all its PRs have merged." bind:value={prUrl} {@attach (el: HTMLInputElement) => el.focus()} />
									<button type="submit" class={btn('primary')} disabled={!prUrl.trim()}>Link PR</button>
									<button type="button" class={btn('ghost')} onclick={() => ((linking = false), (prUrl = ''))}>Cancel</button>
								</form>
							{/if}
						</section>
					</PanelSection>
					{#if got.stats?.timeline.length}
						<section aria-label="Stats" class="-mx-6 -my-2">
							<Stats stats={got.stats} tones={STATE_TONES} words={STATE_WORDS} />
						</section>
					{/if}
					{#if (i.progress === 'saved' || i.progress === 'filed') && (i.state === 'open' || i.state === 'in_progress')}
						<PanelSection title="Queue" id="issue.queue">
							<div class="flex flex-col gap-2.5" role="group" aria-label="Queue">
								{#if place >= 0}<a data-testid="queued" class="{caption} hover:text-foreground" href={resolve('/work')}>{place === 0 ? 'Running from the work queue' : `Queued: ${place === 1 ? 'next' : `number ${place}`} in its repository`}{queuedOneShot && assistant() ? ', as a one-shot' : ''}</a>{/if}
								{#if i.ready && GROOMED[i.groomed]}<p class="m-0 {caption}" data-testid="issue-groomed">Ready for work: {GROOMED[i.groomed]}</p>{/if}
								<div class="flex flex-wrap items-center gap-1.5">
									{#if !i.ready}<button type="button" class={btn('secondary')} onclick={() => markReady(true)}>Mark ready for work</button>{/if}
									{#if !i.ready && runningGoal}<a data-testid="still-running" class="{caption} hover:text-foreground hover:underline" href="{resolve('/local/goal')}?id={encodeURIComponent(runningGoal)}">Still running: end its goal to stop it</a>{/if}
									{#if (i.ready || place >= 0) && place < 0}
										<!-- An approved goal runs as it is when its turn comes. -->
										{#if approved}
											<button type="button" class={btn('secondary')} onclick={() => enqueue(false)}>Queue</button>
											<button type="button" class={btn('ghost')} onclick={() => enqueue(true)}>Queue next</button>
										{/if}
										{#if oneShots && !live && assistant()}<button type="button" class={btn('ghost')} title="One group, no interview or facts" onclick={() => enqueue(false, true)}>Queue as one-shot</button>{/if}
									{/if}
									{#if i.ready}<button type="button" class={btn('ghost')} title="Only an issue marked ready can be queued" onclick={() => markReady(false)}>Not ready</button>{/if}
								</div>
								{#if i.ready && place < 0 && !approved && !oneShots && assistant()}<p class="m-0 {caption}" data-testid="queue-needs-goal">A Work or Idea issue queues once you have set up its goal: its interview, facts and plan.</p>{/if}
								{#if i.ready || place >= 0}
									<Checkbox
										full
										class={caption}
										title="You merge its PR, never the point of contact"
										checked={readerMerges}
										onchange={async (on: boolean) => {
											readerMerges = on;
											if (place < 0) return;
											error = '';
											try {
												await work.setWorkMerge({ issueId: id, readerMerges });
											} catch (err) {
												error = ConnectError.from(err).rawMessage;
											}
										}}>I merge this one</Checkbox
									>
									<!-- A running item's agent is set; a pool run clears the pick. -->
									{#if assistant()}
										<div class="grid min-h-8 grid-cols-[76px_minmax(0,1fr)] items-center gap-x-3">
											<span class={propLabel}>Agent</span>
											<SelectField ariaLabel="Agent" quiet disabled={place === 0} value={picked ? agentKey(picked) : ''} options={[{ value: '', label: "The pool's turn" }, ...agentOptions]} onchange={pickAgent} />
										</div>
									{/if}
								{/if}
							</div>
						</PanelSection>
					{/if}
					<PanelSection title="Details" id="issue.details">
						<dl class="m-0 grid grid-cols-[76px_minmax(0,1fr)] gap-x-3 gap-y-2.5 text-[13px]">
							<dt class={propLabel}>Folder</dt><dd class="m-0 min-w-0 truncate font-mono text-[12px]" title={i.cwd}>{i.cwd}</dd>
							<dt class={propLabel}>Created</dt><dd class="m-0">{new Date(Number(i.createdMs)).toLocaleString()}</dd>
						</dl>
					</PanelSection>
				</aside>

				<div class="min-w-0 px-6 py-8 @3xl:col-start-1 @3xl:row-start-2 @3xl:px-10 @3xl:pt-0">
					<div class="mx-auto max-w-[760px]">
						<section aria-label="Timeline" class="flex flex-col gap-3">
							<h2 class={sectionHead}>Activity</h2>
							<div class="flex items-end gap-2">
								<div class="min-w-0 flex-1"><PRTabs label="Activity" bind:value={view} items={views} /></div>
								<button type="button" class="{btn('ghost')} h-7" aria-pressed={byState} title="Group the activity by the state the issue was in" onclick={() => (byState = !byState)}>Status</button>
								<button type="button" class="{btn('ghost')} h-7" onclick={() => (newest = !newest)}>{newest ? 'Newest first' : 'Oldest first'}</button>
							</div>
							{#if commentOpen}
								<form
									class="flex flex-col gap-2"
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
							{:else}
								<button type="button" aria-label="+ Comment" class="{input} flex items-center text-left text-muted-foreground hover:bg-accent" onclick={() => (commentOpen = true)}>Write a comment…</button>
							{/if}
							{#each groups as group (group.key)}
								{#if group.state}
									<!-- The state the issue was in while these happened: its dot, how long, and when. -->
									<div class="mt-2 flex items-center gap-2 border-b border-border pb-2 text-[14px]" data-testid="activity-state">
										<span class="size-2 flex-none rounded-full bg-current {toneText(STATE_TONES[group.state] ?? 'muted')}" aria-hidden="true"></span>
										<span class="font-medium">{STATE_WORDS[group.state] ?? group.state}</span>
										<span class="rounded bg-secondary px-1.5 py-0.5 font-mono text-[11px] text-muted-foreground">{short((group.to || Date.now()) - group.from)}</span>
										<span class="flex-1"></span>
										<span class="text-[12px] text-muted-foreground">{group.to ? `${when(group.from)} → ${when(group.to)}` : `since ${when(group.from)}`}</span>
									</div>
								{/if}
															<!-- A timeline: a rule down the left, a dot for each recorded change, a card for each comment. -->
								<ol class="relative m-0 flex list-none flex-col gap-1 pl-0 before:absolute before:top-3 before:bottom-3 before:left-[13px] before:w-px before:bg-border">
									{#each group.entries as entry, k (k)}
										<li class="relative pl-10" data-testid="timeline-entry">
											{#if entry.kind === 'event' && entry.text === 'commented'}
												<span class="absolute top-2 left-0 grid size-7 place-items-center rounded-full bg-secondary text-[12px] font-medium" aria-hidden="true">{initial(entry.by)}</span>
												<div class="my-1.5 overflow-hidden rounded-lg border border-border bg-card">
													<p class="m-0 flex items-center gap-1.5 border-b border-border px-4 py-2 text-[13px]">
														<span class="font-medium">{entry.by}</span> commented
														<span class="text-muted-foreground" title={new Date(entry.at).toLocaleString()}>· {when(entry.at)}</span>
													</p>
													<Copyable text={entry.body}>
														{#if entry.html}
															<div {@attach fences} class="anvil-markdown px-4 py-3 text-[14px]">
																<!-- eslint-disable-next-line svelte/no-at-html-tags -- rendered and sanitized on the server (anvil_core::markdown) -->
																{@html entry.html}
															</div>
														{:else}
															<pre class="m-0 px-4 py-3 font-sans text-[14px] whitespace-pre-wrap">{entry.body}</pre>
														{/if}
													</Copyable>
												</div>
											{:else if entry.kind === 'event'}
												<span class="absolute top-1.5 left-0 grid size-7 place-items-center rounded-full bg-secondary text-muted-foreground ring-4 ring-background" aria-hidden="true"><Icon name={ICONS[entry.action] ?? 'info'} size={13} /></span>
												<div class="flex flex-col gap-1 py-2.5">
													<p class="m-0 flex items-baseline gap-3 text-[13px] text-muted-foreground">
														<span class="min-w-0 flex-1"><span class="font-medium text-foreground">{entry.by}</span> {entry.text}</span>
														<span class="flex-none" title={new Date(entry.at).toLocaleString()}>{when(entry.at)}</span>
													</p>
													{#if entry.body}<Copyable text={entry.body}><pre class="m-0 rounded-[var(--ds-radius)] bg-muted px-3 py-2 font-sans text-[13px] whitespace-pre-wrap">{entry.body}</pre></Copyable>{/if}
												</div>
											{:else}
												<span class="absolute top-2 left-0 grid size-7 place-items-center rounded-full bg-secondary text-muted-foreground" aria-hidden="true">
													<svg class="size-3.5" viewBox="0 0 16 16" fill="none" stroke="currentColor" stroke-width="1.5"><path d="M3 4h10M3 8h10M3 12h6" /></svg>
												</span>
												<details class="group/t my-1.5 overflow-hidden rounded-lg border border-border bg-card">
													<summary class="flex cursor-pointer list-none items-center gap-2 px-4 py-2 text-[13px] hover:bg-accent [&::-webkit-details-marker]:hidden">
														<svg class="size-3.5 flex-none -rotate-90 text-muted-foreground group-open/t:rotate-0" viewBox="0 0 16 16" fill="none" stroke="currentColor" stroke-width="1.5" aria-hidden="true"><path d="m4 6 4 4 4-4" /></svg>
														{#if entry.kind === 'proposal'}
															<span class="min-w-0 flex-1 truncate font-medium">Proposal {entry.n}: {entry.decision}</span>
															{#if entry.by}<span class={caption}>{entry.by}</span>{/if}
														{:else}
															<span class="min-w-0 flex-1 font-medium">Conversation</span>
														{/if}
														<span class={caption} title={new Date(entry.at).toLocaleString()}>{when(entry.at)}</span>
													</summary>
													{#if entry.kind === 'proposal'}
														<Copyable text={entry.markdown}>
															<div {@attach fences} class="anvil-markdown border-t border-border px-4 py-3">
																<!-- eslint-disable-next-line svelte/no-at-html-tags -- rendered and sanitized on the server (anvil_core::markdown) -->
																{@html entry.html}
															</div>
														</Copyable>
														{#if entry.feedback}<Copyable text={entry.feedback} class="mx-4 mb-3"><pre class="m-0 whitespace-pre-wrap rounded bg-muted p-2 font-sans" data-testid="feedback">{entry.feedback}</pre></Copyable>{/if}
													{:else}
														<Copyable text={entry.markdown}>
															<div {@attach fences} class="anvil-markdown border-t border-border px-4 py-3" data-testid="conversation">
																<!-- eslint-disable-next-line svelte/no-at-html-tags -- rendered and sanitized on the server (anvil_core::markdown) -->
																{@html entry.html}
															</div>
														</Copyable>
													{/if}
												</details>
											{/if}
										</li>
									{/each}
								</ol>
							{/each}
							{#if got.issue.sessionId && !got.stages.some((s) => s.stage === 'interview')}
								<p class="m-0 py-2.5 {caption}">The conversation is read from the session's transcript when the issue is saved.</p>
							{/if}
						</section>
					</div>
				</div>
			</div>
		{/if}
	</div>
</div>
