<!--
	One issue (goals/new-issue, goals/workflow-in-app): the issue, its type and state, Save or File on Forgejo while it
	can be, and one timeline: each proposal with your decision and feedback, the conversation read from the session's
	transcript, every recorded change with who made it, and the comments. It follows the issue live (WatchIssue).
	Close needs evidence, Park a reason; Archive hides it from the lists and keeps it. Export as markdown downloads the
	whole record. A saved issue can be set up as a goal (goals/group-sessions), and links to its goals.
-->
<script lang="ts">
	import { page } from '$app/state';
	import { resolve } from '$app/paths';
	import { ConnectError } from '@connectrpc/connect';
	import { goto } from '$app/navigation';
	import { goal, issue as issues } from '#lib/api.ts';
	import type { Goal } from '../../../client/anvil/v1/goal_pb.ts';
	import IssueActions from '#lib/IssueActions.svelte';
	import IssueState from '#lib/IssueState.svelte';
	import { btn, input, SplitButton, textarea, Toolbar } from '@anvil/design-system';
	import type { GetIssueResponse, IssueEvent } from '../../../client/anvil/v1/issue_pb.ts';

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
		| { kind: 'proposal'; at: number; n: number; markdown: string; decision: string; feedback: string; by: string }
		| { kind: 'conversation'; at: number; markdown: string }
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
			case 'type':
				return { text: `type ${words(value(e.fromJson))} → ${words(value(e.toJson))}`, body: '' };
			case 'saved':
				return { text: 'saved it: open', body: '' };
			case 'filed':
				return { text: 'filed it on Forgejo', body: text(to.url) };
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
					markdown: s.markdown,
					decision: words(j.decision ?? 'not decided'),
					feedback: text(j.feedback),
					by: proposedBy.get(s.n) ?? ''
				};
			});
		const talk = got.stages.find((s) => s.stage === 'interview');
		if (talk) out.push({ kind: 'conversation', at: Number(talk.createdMs), markdown: talk.markdown });
		for (const e of got.events) {
			if (e.action === 'proposed' || e.action === 'decided') continue;
			out.push({ kind: 'event', at: Number(e.atMs), by: who(e), ...describe(e) });
		}
		return out.sort((a, b) => a.at - b.at);
	});

	// A goal being set up or worked on hides the split button (Anvil refuses a second one).
	const live = $derived(goals.some((g) => g.progress === 'setup' || g.progress === 'ready'));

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
			// eslint-disable-next-line svelte/no-navigation-without-resolve -- the route is resolved; only the query differs
			await goto(`${resolve('/local/terminal')}?id=${encodeURIComponent(r.sessionId)}`);
		} catch (e) {
			error = ConnectError.from(e).rawMessage;
		} finally {
			starting = false;
		}
	}

	let comment = $state('');
	let commenting = $state(false);
	async function addComment() {
		commenting = true;
		error = '';
		try {
			await issues.addIssueComment({ id, body: comment });
			comment = '';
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

	function exportMarkdown() {
		if (!got?.issue) return;
		const a = document.createElement('a');
		a.href = URL.createObjectURL(new Blob([got.markdown], { type: 'text/markdown' }));
		a.download = `${got.issue.title.replace(/[^\w -]+/g, '').trim() || 'issue'}.md`;
		a.click();
		URL.revokeObjectURL(a.href);
	}
</script>

<svelte:head><title>{got?.issue?.title ?? 'Issue'} · Anvil</title></svelte:head>

<div class="grid h-full min-h-0 grid-cols-[minmax(0,1fr)] grid-rows-[auto_minmax(0,1fr)]">
	<Toolbar title={got?.issue?.title ?? 'Issue'}>
		{#snippet lead()}<a class="font-mono text-[11px] uppercase tracking-[.06em] text-muted-foreground hover:text-foreground" href={resolve('/local')}>← Local</a>{/snippet}
		{#if got?.issue}
			{#if !got.issue.archivedMs}<button type="button" class={btn()} onclick={archive}>Archive</button>{/if}
			<button type="button" class={btn()} onclick={exportMarkdown}>Export as markdown</button>
		{/if}
	</Toolbar>
	<div class="min-h-0 overflow-y-auto">
		<div class="mx-auto flex max-w-5xl flex-col gap-4 px-6 pt-4 pb-8">
			{#if error}<p role="alert" class="text-[var(--ds-danger)]">{error}</p>{/if}
			{#if streamError}<p role="status" class="text-[length:var(--type-caption)] text-[var(--ds-warning)]">Reconnecting: {streamError}</p>{/if}
			{#if got?.issue}
				{@const i = got.issue}
				<p class="text-[length:var(--type-caption)] text-muted-foreground">
					{i.cwd} · {new Date(Number(i.createdMs)).toLocaleString()}{#if i.archivedMs}&nbsp;· archived {new Date(Number(i.archivedMs)).toLocaleString()}{/if}
				</p>
				<IssueActions issue={i} />
				{#if i.state}<IssueState issue={i} />{/if}
				{#if (i.progress === 'saved' || i.progress === 'filed') && (i.state === 'open' || i.state === 'in_progress') && !live}
					<div class="flex flex-wrap gap-2">
						<SplitButton label={startLabel} items={startItems} disabled={starting} onclick={start} />
					</div>
				{/if}
				{#if goals.length}
					<ul class="flex flex-col gap-1 text-[length:var(--type-control)]" aria-label="Goals of this issue">
						{#each goals as g (g.id)}
							<li><a class="underline" href="{resolve('/local/goal')}?id={encodeURIComponent(g.id)}">Goal: {g.title}</a> <span class="text-muted-foreground">· {g.progress.replaceAll('_', ' ')}</span></li>
						{/each}
					</ul>
				{/if}
				<pre class="whitespace-pre-wrap rounded-md border bg-card p-3 font-sans text-[length:var(--type-prose)]" data-testid="issue-body">{i.body}</pre>
				{#if i.replaces}<p class="text-[length:var(--type-control)] text-muted-foreground" data-testid="issue-replaces">Was: {i.replaces}</p>{/if}

				<section aria-label="Pull requests" class="flex flex-col gap-2">
					{#if got.links.length}
						<ul class="flex flex-col gap-1 text-[length:var(--type-control)]">
							{#each got.links as l (l.url)}
								<!-- eslint-disable-next-line svelte/no-navigation-without-resolve -- the PR on Forgejo -->
								<li data-testid="issue-link"><a class="underline" href={l.url} target="_blank" rel="noreferrer">{l.repo}#{l.number}</a></li>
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
						<input class="{input} min-w-80 flex-1" aria-label="Pull request url" placeholder="Link a PR: its page on Forgejo. Its merge closes the issue." bind:value={prUrl} />
						<button type="submit" class={btn()} disabled={!prUrl.trim()}>Link PR</button>
					</form>
				</section>

				<section aria-label="Timeline" class="flex flex-col gap-2">
					<h2 class="font-semibold">Timeline</h2>
					<ol class="flex flex-col gap-2">
						{#each timeline as entry, k (k)}
							<li class="rounded-md border p-2" data-testid="timeline-entry">
								{#if entry.kind === 'proposal'}
									<details>
										<summary class="cursor-pointer">Proposal {entry.n}: {entry.decision}{#if entry.by}<span class="text-muted-foreground"> · {entry.by}</span>{/if}</summary>
										<pre class="mt-2 whitespace-pre-wrap font-sans">{entry.markdown}</pre>
										{#if entry.feedback}<pre class="mt-2 whitespace-pre-wrap rounded bg-muted p-2 font-sans" data-testid="feedback">{entry.feedback}</pre>{/if}
									</details>
								{:else if entry.kind === 'conversation'}
									<details open>
										<summary class="cursor-pointer">Conversation</summary>
										<pre class="mt-2 whitespace-pre-wrap font-sans" data-testid="conversation">{entry.markdown}</pre>
									</details>
								{:else}
									<p class="text-[length:var(--type-control)]">
										<span class="font-medium">{entry.by}</span>
										{entry.text}
										<span class="text-[length:var(--type-caption)] text-muted-foreground"> · {new Date(entry.at).toLocaleString()}</span>
									</p>
									{#if entry.body}<pre class="mt-1 whitespace-pre-wrap font-sans">{entry.body}</pre>{/if}
								{/if}
							</li>
						{/each}
					</ol>
					{#if got.issue.sessionId && !got.stages.some((s) => s.stage === 'interview')}
						<p class="text-muted-foreground">The conversation is read from the session's transcript when the issue is saved.</p>
					{/if}
				</section>

				<form
					class="flex flex-col gap-2"
					onsubmit={(e) => {
						e.preventDefault();
						void addComment();
					}}
				>
					<textarea class={textarea} aria-label="Comment on the issue" placeholder="Comment (markdown)" bind:value={comment}></textarea>
					<div><button type="submit" class={btn()} disabled={commenting || !comment.trim()}>Comment</button></div>
				</form>
			{/if}
		</div>
	</div>
</div>
