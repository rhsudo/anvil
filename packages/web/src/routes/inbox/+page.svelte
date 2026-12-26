<!--
	The inbox (goals/sessions-message-each-other-through-anvi): threads per repository where the reader and Anvil's
	agent sessions write. A thread waits for the reader when an agent wrote last, a question is open or a message is
	held past the agent-to-agent cap. The reader writes, tags running sessions with @, answers questions and lets held
	messages through. Above the threads, the proposals sessions wait on (decided here with the same panels as beside the
	terminal), the manual steps group sessions stopped on (ticked here), and red CI on a goal's PR or main (each failure
	marked touched or a known flake; Rerun when all are flakes). Only what the reader can act on: nothing guessed (an idle session), nothing that only links out of the
	app. Live from the terminals stream.
-->
<script lang="ts">
	import Title from '#lib/Title.svelte';
	import { onMount, untrack } from 'svelte';
	import { page } from '$app/state';
	import { goto } from '$app/navigation';
	import { resolve } from '$app/paths';
	import { ConnectError } from '@connectrpc/connect';
	import { btn, EmptyState, Icon, iconBtn, input, menuItem, SelectField, tag, type IconName } from '@anvil/design-system';
	import { clock, short } from '#lib/duration.ts';
	import Editor from '#lib/Editor.svelte';
	import SessionPanels from '#lib/SessionPanels.svelte';
	import { proposals } from '#lib/issues.svelte.ts';
	import { goal, inbox, issue, local } from '#lib/api.ts';
	import { inboxList } from '#lib/inbox.svelte.ts';
	import { assistant } from '#lib/mode.svelte.ts';
	import { mentionAt, mentionCandidates, reachable, stillShut, tagLabel } from '#lib/mentions.ts';
	import { folderName, kindLabel, sessionName, sessions } from '#lib/terminals.svelte.ts';
	import type { InboxMessage, InboxQuestion } from '../../client/anvil/v1/inbox_pb.ts';

	const selected = $derived(page.url.searchParams.get('thread') ?? '');
	// A proposal opened from its row: the proposing session's id.
	const opened = $derived(page.url.searchParams.get('proposal') ?? '');
	const creating = $derived(page.url.searchParams.has('new'));
	// A manual step opened from its row: `<goal id> <step id>`.
	const stepKey = (s: { goalId: string; stepId: string }) => `${s.goalId} ${s.stepId}`;
	const openedStep = $derived(page.url.searchParams.get('step') ?? '');
	// Quiet mode hides the agents' proposals and a goal's manual steps (kept, and back in Assistant mode); red CI stays.
	const steps = $derived(assistant() ? inboxList.steps : []);
	const step = $derived(steps.find((s) => stepKey(s) === openedStep));
	// A red CI card opened from its row: its id.
	const openedCi = $derived(page.url.searchParams.get('ci') ?? '');
	const ci = $derived(inboxList.ci.find((c) => c.id === openedCi));
	let rerunHow = $state('');
	let stepNote = $state('');
	let repoFilter = $state('');
	// The Closed filter: closed threads instead of open ones.
	let showClosed = $state(false);
	let error = $state('');

	// The added repositories, for a new thread and the filter.
	let added = $state<{ path: string; name: string }[]>([]);
	// A row's repository is the filter's, or a folder inside it (a session started in a subfolder).
	const inRepo = (path: string) => !repoFilter || path === repoFilter || path.startsWith(`${repoFilter}/`);
	const sessionOf = (id: string) => sessions.list.find((s) => s.id === id);
	const stepSession = $derived(step ? sessionOf(step.sessionId) : undefined);
	// What waits for the reader outside the threads: each proposal.
	const asked = $derived(
		(assistant() ? proposals.list : []).flatMap((p) => {
			const s = sessionOf(p.sessionId);
			return s ? [{ p, s }] : [];
		})
	);
	const repos = $derived(
		[...new Set([...added.map((r) => r.path), ...inboxList.threads.map((t) => t.repo), ...asked.map((a) => a.s.repo), ...steps.map((s) => s.repo), ...inboxList.ci.map((c) => c.repo)])]
			.filter(Boolean)
			.sort((a, b) => folderName(a).localeCompare(folderName(b)))
	);
	const shown = $derived(inboxList.threads.filter((t) => inRepo(t.repo) && t.closed === showClosed));
	const askedShown = $derived(asked.filter((a) => inRepo(a.s.repo)));
	const stepsShown = $derived(steps.filter((s) => inRepo(s.repo)));
	const ciShown = $derived(inboxList.ci.filter((c) => inRepo(c.repo)));
	const MARK: Record<string, string> = { touched: 'touched by the change', flake: 'known flake' };
	const proposal = $derived(asked.find((a) => a.p.sessionId === opened));
	const openedSession = $derived(opened ? sessionOf(opened) : undefined);
	const KIND: Record<string, string> = { issue: 'Issue', interview: 'Interview', facts: 'Facts', plan: 'Plan', draft: 'Plan', verify: 'Verify correction' };
	const proposalName = $derived(proposal ? `${KIND[proposal.p.kind] ?? 'Proposal'}: ${proposal.p.title || sessionName(proposal.s)}` : undefined);
	const thread = $derived(inboxList.threads.find((t) => t.id === selected));
	// What is open goes when the reader leaves its list: another repository picked, or Closed toggled away from it. The
	// first run is the page's arrival: a link may open a closed thread, or one of another repository.
	let arrived = false;
	$effect(() => {
		void [repoFilter, showClosed];
		untrack(() => {
			if (!arrived) {
				arrived = true;
				return;
			}
			const repo = thread?.repo ?? step?.repo ?? ci?.repo ?? asked.find((a) => a.p.sessionId === opened)?.s.repo;
			if ((repo !== undefined && !inRepo(repo)) || (thread && thread.closed !== showClosed)) void goto(resolve('/inbox'));
		});
	});
	// The Anvil key of each named goal's issue, read once per goal (a key, once set, never changes); a goal tried once
	// is never read again, found or not.
	let goalKeys = $state<Record<string, string>>({});
	// Not reactive on purpose: adding to it must not run the effect again.
	// eslint-disable-next-line svelte/prefer-svelte-reactivity
	const triedGoals = new Set<string>();
	$effect(() => {
		const named = [...(thread?.messages.map((m) => m.goalId) ?? []), step?.goalId ?? ''];
		const fresh = [...new Set(named)].filter((id) => id && !triedGoals.has(id));
		if (!fresh.length) return;
		fresh.forEach((id) => triedGoals.add(id));
		Promise.all([goal.listGoals({}), issue.listIssues({})])
			.then(([gs, is]) => {
				const keyOf = new Map(is.issues.map((i) => [i.id, i.key]));
				const next = { ...goalKeys };
				for (const g of gs.goals) if (keyOf.get(g.issueId)) next[g.id] = keyOf.get(g.issueId) ?? '';
				goalKeys = next;
			})
			.catch(() => {});
	});
	const taggable = $derived(sessions.list.filter(reachable));

	onMount(() => {
		void local.getLocal({}).then(
			(r) => (added = r.repos.map((x) => ({ path: x.path, name: x.name }))),
			() => {}
		);
	});

	let body = $state('');
	let subject = $state('');
	let newRepo = $state('');
	let tags = $state<string[]>([]);
	let busy = $state(false);
	const toggle = (id: string) => (tags = tags.includes(id) ? tags.filter((t) => t !== id) : [...tags, id]);
	// A reply reaches the session that started the thread (Anvil tags it): the box shows that tag, while it runs.
	const starter = $derived(thread?.messages[0]?.sessionId ?? '');
	const starterTags = () => (starter && untrack(() => taggable.some((s) => s.id === starter)) ? [starter] : []);
	let taggedFor = '';
	$effect(() => {
		void starter;
		if (selected !== taggedFor) {
			taggedFor = selected;
			tags = starterTags();
		}
	});

	// The @ list: typing @ offers the repository's running repository and goal sessions; a pick tags it.
	const composeRepo = $derived(creating ? newRepo : (thread?.repo ?? ''));
	const typing = $derived(mentionAt(body));
	// The @ a pick or Escape closed (`stillShut`).
	let shut = $state<{ at: number; query: string } | null>(null);
	const choices = $derived(typing && !stillShut(typing, shut) ? mentionCandidates(sessions.list, composeRepo, typing.query, sessionName) : []);
	let picked = $state(0);
	$effect(() => {
		void typing?.query;
		picked = 0;
	});
	// Within the list: it can shrink under the pick (another repository chosen, a session ended).
	const active = $derived(Math.min(picked, choices.length - 1));
	function pickMention(s: (typeof sessions.list)[number]) {
		if (!typing) return;
		body = `${body.slice(0, typing.at)}@${sessionName(s)} `;
		shut = { at: typing.at, query: `${sessionName(s)} ` };
		if (!tags.includes(s.id)) tags = [...tags, s.id];
	}
	function mentionKey(e: KeyboardEvent) {
		if (!choices.length || !typing) return false;
		const n = choices.length;
		if (e.key === 'ArrowDown') picked = (active + 1) % n;
		else if (e.key === 'ArrowUp') picked = (active - 1 + n) % n;
		else if (e.key === 'Enter' || e.key === 'Tab') pickMention(choices[active]);
		else if (e.key === 'Escape') shut = typing;
		else return false;
		return true;
	}

	async function run(what: () => Promise<unknown>) {
		busy = true;
		error = '';
		try {
			await what();
			return true;
		} catch (e) {
			error = ConnectError.from(e).rawMessage;
			return false;
		} finally {
			busy = false;
		}
	}

	async function send() {
		if (await run(() => inbox.sendMessage({ threadId: selected, body, tags }))) {
			body = '';
			tags = starterTags();
		}
	}

	async function start() {
		let id = '';
		const ok = await run(async () => (id = (await inbox.startThread({ repo: newRepo, subject, body, tags })).threadId));
		if (ok) {
			body = '';
			subject = '';
			tags = [];
			void goto(resolve(`/inbox?thread=${encodeURIComponent(id)}`));
		}
	}

	// The reader's picks per message and question.
	let picks = $state<Record<string, string[]>>({});
	const key = (m: InboxMessage, q: InboxQuestion) => `${m.id}/${q.id}`;
	function pick(m: InboxMessage, q: InboxQuestion, option: string) {
		const k = key(m, q);
		const now = picks[k] ?? [];
		picks[k] = q.multiple ? (now.includes(option) ? now.filter((o) => o !== option) : [...now, option]) : [option];
	}
	const answer = (m: InboxMessage) =>
		run(() =>
			inbox.answerQuestions({
				messageId: m.id,
				answers: m.questions.filter((q) => !q.answer.length && picks[key(m, q)]?.length).map((q) => ({ questionId: q.id, optionIds: picks[key(m, q)] }))
			})
		);
	const author = (m: InboxMessage) => (m.author === 'reader' ? 'You' : m.sender || m.authorName);
	const time = (iso: string) => new Date(iso).toLocaleString();
	// The ages move on while the page stays open.
	let now = $state(Date.now());
	$effect(() => {
		const tick = setInterval(() => (now = Date.now()), 15_000);
		return () => clearInterval(tick);
	});
	// A thread opens at its newest message; a new one keeps the view at the bottom when the reader was there.
	let pane = $state<HTMLElement>();
	let seen = { id: '', count: 0 };
	$effect(() => {
		const id = thread?.id ?? '';
		const count = thread?.messages.length ?? 0;
		const el = pane;
		untrack(() => {
			if (!el || !id) return;
			const atBottom = el.scrollHeight - el.scrollTop - el.clientHeight < 80;
			const jump = id !== seen.id || (count > seen.count && atBottom);
			seen = { id, count };
			if (jump) requestAnimationFrame(() => el.scrollTo({ top: el.scrollHeight }));
		});
	});
	const caption = 'px-4 pt-3 pb-1 text-[11.5px] font-medium tracking-wide text-muted-foreground uppercase';
</script>

<Title page="Inbox" />

<div class="grid h-full min-h-0 grid-cols-[minmax(280px,380px)_1fr]">
	<aside class="flex min-h-0 flex-col border-r border-[var(--ds-line)]" aria-label="Threads">
		<header class="flex h-11 flex-none items-center gap-1 border-b border-[var(--ds-line)] pr-2 pl-4">
			<h1 class="m-0 text-[14px] font-semibold">{showClosed ? 'Closed' : 'Inbox'}</h1>
			<span class="ml-1 font-mono text-[12px] text-muted-foreground" data-testid="inbox-count">{askedShown.length + stepsShown.length + ciShown.length + shown.length}</span>
			<span class="flex-1"></span>
			{#if repos.length > 1}
				<div class="w-40">
					<SelectField ariaLabel="Repository" bind:value={repoFilter} options={[{ value: '', label: 'All repositories' }, ...repos.map((r) => ({ value: r, label: folderName(r) }))]} />
				</div>
			{:else}
				<!-- One repository: nothing to filter, but the control stays where the reader expects it. -->
				<div class="hidden"><SelectField ariaLabel="Repository" bind:value={repoFilter} options={[{ value: '', label: 'All repositories' }, ...repos.map((r) => ({ value: r, label: folderName(r) }))]} /></div>
			{/if}
			<button type="button" class={iconBtn} aria-pressed={showClosed} aria-label="Closed" title={showClosed ? 'Back to open threads' : 'Closed threads'} onclick={() => (showClosed = !showClosed)}
				><Icon name="archive" size={15} /></button
			>
			<a class={iconBtn} href="{resolve('/inbox')}?new" aria-label="New thread" title="New thread"><Icon name="plus" size={15} /></a>
		</header>
		<ul class="min-h-0 flex-1 overflow-auto">
			{#if askedShown.length || stepsShown.length || ciShown.length}
				<li class={caption}>Waiting for you</li>
				{#each askedShown as a (a.p.sessionId)}
					<li>
						{@render row({
							query: `proposal=${encodeURIComponent(a.p.sessionId)}`,
							current: a.p.sessionId === opened,
							testid: 'inbox-proposal',
							icon: 'file',
							title: `${KIND[a.p.kind] ?? 'Proposal'}: ${a.p.title || sessionName(a.s)}`,
							sub: `${folderName(a.s.repo)} · ${sessionName(a.s)}`,
							dot: 'warning'
						})}
					</li>
				{/each}
				{#each stepsShown as s (stepKey(s))}
					<li>
						{@render row({
							query: `step=${encodeURIComponent(stepKey(s))}`,
							current: stepKey(s) === openedStep,
							testid: 'inbox-step',
							icon: 'check',
							title: `Check step ${s.stepId}: ${s.text}`,
							sub: `${folderName(s.repo)} · group ${s.groupN} of ${s.goalTitle}`,
							at: s.at,
							dot: 'warning'
						})}
					</li>
				{/each}
				{#each ciShown as c (c.id)}
					<li>
						{@render row({
							query: `ci=${encodeURIComponent(c.id)}`,
							current: c.id === openedCi,
							testid: 'inbox-ci',
							icon: 'alert',
							title: `CI red on ${c.target}: ${c.failures.length} ${c.failures.length === 1 ? 'failure' : 'failures'}`,
							sub: `${folderName(c.repo)} · ${c.sha.slice(0, 10)}`,
							at: c.at,
							dot: 'danger'
						})}
					</li>
				{/each}
				<li class={caption}>Threads</li>
			{/if}
			{#each shown as t (t.id)}
				{@const last = t.messages.at(-1)}
				<li>
					{@render row({
						query: `thread=${encodeURIComponent(t.id)}`,
						current: t.id === selected,
						testid: 'inbox-thread',
						icon: 'chat',
						title: t.subject,
						sub: `${folderName(t.repo)} · ${last ? `${author(last)}: ${last.body.replace(/[*_`#>]+/g, '').replace(/\s+/g, ' ')}` : ''}`,
						at: last?.at,
						dot: t.waiting ? 'warning' : undefined
					})}
				</li>
			{:else}
				<li class="p-3">
					{#if showClosed}<EmptyState title="No closed threads" text="A thread you close, or one whose goal is done, is here until someone writes in it." />
					{:else}<EmptyState title="No threads" text="Start one, or wait for a session to write." />{/if}
				</li>
			{/each}
		</ul>
	</aside>

	<section class="flex min-h-0 flex-col overflow-auto" bind:this={pane} aria-label={proposalName ?? (opened ? 'Proposal' : openedStep ? 'Manual step' : openedCi ? 'Red CI' : creating ? 'New thread' : (thread?.subject ?? 'Thread'))}>
		{#if error}<p role="alert" class="m-3 text-[12.5px] text-[var(--ds-danger)]">{error}</p>{/if}
		{#if ci}
			<header class="flex flex-col gap-0.5 border-b border-[var(--ds-line)] p-3">
				<h2 class="text-[15px] font-semibold">CI red on {ci.target}</h2>
				<!-- eslint-disable-next-line svelte/no-navigation-without-resolve -- the PR or commit on Forgejo -->
				<a class="font-mono text-[10.5px] text-muted-foreground underline-offset-2 hover:underline" href={ci.url} target="_blank" rel="noreferrer"
					>{folderName(ci.repo)} · {ci.sha.slice(0, 10)} · <time datetime={ci.at}>{clock(ci.at, now)}</time> ↗</a
				>
			</header>
			<ol class="flex flex-col gap-2 p-3">
				{#each ci.failures as f, i (i)}
					<li class="flex flex-col gap-1 rounded-md border border-[var(--ds-line)] p-2.5" data-testid="ci-failure">
						<div class="flex flex-wrap items-center gap-2 text-[12.5px]">
							<span class="font-mono font-medium">{f.test || f.check}</span>
							{#if f.mark}<span class="rounded bg-muted px-1.5 font-mono text-[10.5px]" data-testid="ci-mark">{MARK[f.mark] ?? f.mark}</span>{/if}
							{#if f.location}<span class="font-mono text-[10.5px] text-muted-foreground">{f.location}</span>{/if}
						</div>
						{#if f.error}<pre class="m-0 overflow-auto text-[11.5px] whitespace-pre-wrap">{f.error}</pre>{/if}
					</li>
				{/each}
			</ol>
			<div class="flex items-center gap-2 px-3">
				{#if ci.rerun}
					<button
						class={btn('primary')}
						disabled={busy}
						onclick={async () => {
							const id = ci.id;
							await run(async () => (rerunHow = (await inbox.rerunCi({ id })).how));
						}}>Rerun</button
					>
				{:else}
					<p class="m-0 text-[12.5px] text-muted-foreground">Not every failure is a known flake: fix the cause, or file it as "Flaky …" with the test's name.</p>
				{/if}
				{#if rerunHow}<p class="m-0 text-[12.5px]" role="status">CI runs again ({rerunHow}): the card goes when it passes.</p>{/if}
			</div>
		{:else if openedCi}
			<p class="m-3 text-[12.5px] text-muted-foreground" data-testid="ci-green">CI is green there again: nothing waits for you.</p>
		{:else if step}
			<!-- Shaped as a thread: the session's ask as its message, then the step to tick. -->
			<header class="flex flex-col gap-0.5 border-b border-[var(--ds-line)] p-3">
				<h2 class="text-[15px] font-semibold">Check step {step.stepId}: {step.text}</h2>
				<a class="font-mono text-[10.5px] text-muted-foreground underline-offset-2 hover:underline" href="{resolve('/local/goal')}?id={encodeURIComponent(step.goalId)}"
					>{folderName(step.repo)} · group {step.groupN}: {step.groupTitle} · {#if goalKeys[step.goalId]}<span data-testid="issue-key">{goalKeys[step.goalId]}</span> · {/if}{step.goalTitle}</a
				>
			</header>
			<ol class="flex flex-col gap-3 p-3">
				<li class="flex flex-col gap-1.5 rounded-md border border-[var(--ds-line)] p-2.5" data-testid="inbox-message">
					<div class="flex items-center gap-2 text-[12px]">
						{#if stepSession}
							<a class="font-medium underline-offset-2 hover:underline" href="{resolve('/local/terminal')}?id={encodeURIComponent(stepSession.id)}">{sessionName(stepSession)}</a>
						{:else}
							<span class="font-medium">Group {step.groupN}</span>
						{/if}
						<time class="font-mono text-[10.5px] text-muted-foreground" datetime={step.at}>{clock(step.at, now)}</time>
					</div>
					<div class="anvil-markdown text-[13px]">
						<!-- eslint-disable-next-line svelte/no-at-html-tags -- rendered and sanitized on the server (anvil_core::markdown) -->
						{@html step.askHtml}
					</div>
					<fieldset class="flex flex-col gap-1.5 rounded-md bg-muted/40 p-2">
						<legend class="text-[12.5px] font-medium">Step {step.stepId}: {step.text}</legend>
						<textarea class={input} rows="2" aria-label="What you checked" placeholder="What you checked (optional, goes in the PR)" bind:value={stepNote}></textarea>
						<div>
							<button
								class={btn('primary')}
								disabled={busy}
								onclick={async () => {
									const s = step;
									if (s && (await run(() => goal.tickStep({ goalId: s.goalId, stepId: s.stepId, reason: stepNote.trim() })))) stepNote = '';
								}}>Tick</button
							>
						</div>
					</fieldset>
				</li>
			</ol>
		{:else if openedStep}
			<p class="m-3 text-[12.5px] text-muted-foreground" data-testid="step-ticked">Ticked: that step no longer waits for you.</p>
		{:else if proposal}
			<header class="flex flex-col gap-0.5 border-b border-[var(--ds-line)] p-3">
				<h2 class="text-[15px] font-semibold">{proposalName}</h2>
				<a class="font-mono text-[10.5px] text-muted-foreground underline-offset-2 hover:underline" href="{resolve('/local/terminal')}?id={encodeURIComponent(proposal.s.id)}"
					>{folderName(proposal.s.repo)} · {sessionName(proposal.s)} · <time datetime={proposal.p.at}>{clock(proposal.p.at, now)}</time></a
				>
			</header>
		{:else if opened}
			<p class="m-3 text-[12.5px] text-muted-foreground" data-testid="proposal-decided">Decided: that proposal no longer waits for you.</p>
		{/if}
		<!-- Kept while the proposal is open, decided or not: after an approval it holds the issue's Save and File. -->
		{#if openedSession}
			<div class="flex min-h-0 flex-1 flex-col"><SessionPanels id={openedSession.id} s={openedSession} fill /></div>
		{:else if opened}
			<!-- the session is gone: nothing more to show -->
		{:else if creating}
			<div class="flex flex-col gap-2 p-3">
				<h2 class="text-[15px] font-semibold">New thread</h2>
				<div class="w-72">
					<SelectField ariaLabel="New thread's repository" bind:value={newRepo} options={[{ value: '', label: 'Repository…', disabled: true }, ...added.map((r) => ({ value: r.path, label: r.name }))]} />
				</div>
				<input class={input} aria-label="Subject" placeholder="Subject" bind:value={subject} />
				{@render composer('Start thread', start, !newRepo)}
			</div>
		{:else if thread}
			<header class="sticky top-0 z-10 flex items-center gap-2 border-b border-[var(--ds-line)] bg-background px-6 py-3">
				<div class="flex min-w-0 flex-1 flex-col gap-0.5">
					<h2 class="m-0 truncate text-[16px] font-semibold">{thread.subject}</h2>
					<span class="text-[12px] text-muted-foreground">{folderName(thread.repo)}{thread.closed ? ' · closed: writing here reopens it' : ''}</span>
				</div>
				{#if !thread.closed}
					{@const id = thread.id}
					<button
						type="button"
						class={btn('ghost')}
						disabled={busy}
						onclick={async () => {
							// A closed thread leaves the open list, and the screen with it.
							if ((await run(() => inbox.closeThread({ threadId: id }))) && !showClosed) await goto(resolve('/inbox'));
						}}>Close</button
					>
				{/if}
			</header>
			<ol class="flex flex-1 flex-col px-6 py-2">
				{#each thread.messages as m (m.id)}
					<li class="flex gap-3 py-3" data-testid="inbox-message">
						<span
							class="mt-0.5 grid size-6 flex-none place-items-center rounded-full text-[11px] font-semibold {m.author === 'reader' ? 'bg-primary text-primary-foreground' : 'bg-muted text-foreground'}"
							aria-hidden="true">{author(m).replace(/^[^A-Za-z0-9]*/, '').charAt(0).toUpperCase()}</span
						>
						<div class="flex min-w-0 flex-1 flex-col gap-1.5">
						<div class="flex flex-wrap items-baseline gap-x-2 text-[12.5px]">
							{#if !m.sessionId}
								<span class="font-medium">{author(m)}</span>
							{:else}
								<a class="font-medium underline-offset-2 hover:underline" href="{resolve('/local/terminal')}?id={encodeURIComponent(m.sessionId)}">{m.sender || m.authorName}</a>
								{#if m.goalId && assistant()}
									<a class="text-muted-foreground underline-offset-2 hover:underline" href="{resolve('/local/goal')}?id={encodeURIComponent(m.goalId)}"
										>{#if goalKeys[m.goalId]}<span data-testid="issue-key">{goalKeys[m.goalId]}</span> · {/if}{m.goalTitle}</a
									>
								{/if}
							{/if}
							<time class="text-[12px] text-muted-foreground" datetime={m.at} title={time(m.at)}>{clock(m.at, now)}</time>
							{#if m.info}<span class={tag} title="Asks you nothing">info</span>{/if}
						</div>
						<div class="anvil-markdown text-[13px]">
							<!-- eslint-disable-next-line svelte/no-at-html-tags -- rendered and sanitized on the server (anvil_core::markdown) -->
							{@html m.bodyHtml}
						</div>
						{#if m.tags.length}
							<p class="font-mono text-[10.5px] text-muted-foreground">
								{#each m.tags as g, i (g.sessionId)}{i ? ', ' : ''}@{g.sessionName} ({g.delivered ? 'delivered' : 'waiting'}){/each}
							</p>
						{/if}
						{#each m.questions as q (q.id)}
							<fieldset class="flex flex-col gap-1 rounded-md bg-muted/40 p-2">
								<legend class="text-[12.5px] font-medium">{q.prompt}</legend>
								<div class="flex flex-wrap gap-1">
									{#each q.options as o (o.id)}
										<button
											type="button"
											class={btn('ghost')}
											aria-pressed={q.answer.length ? q.answer.includes(o.id) : (picks[key(m, q)] ?? []).includes(o.id)}
											disabled={!!q.answer.length || busy}
											onclick={() => pick(m, q, o.id)}>{o.label}</button
										>
									{/each}
								</div>
							</fieldset>
						{/each}
						{#if m.questions.some((q) => !q.answer.length)}
							<button type="button" class="{btn()} self-start" disabled={busy} onclick={() => answer(m)}>Answer</button>
						{/if}
						{#if m.held}
							<div class="flex items-center gap-2 text-[12px] text-[var(--ds-warning)]">
								<span>Held: agents wrote 3 messages here since you did. It reaches no one until you OK it.</span>
								<button type="button" class={btn()} disabled={busy} onclick={() => run(() => inbox.releaseMessage({ messageId: m.id }))}>Let it through</button>
							</div>
						{/if}
						</div>
					</li>
				{/each}
			</ol>
			<div class="sticky bottom-0 border-t border-[var(--ds-line)] bg-background px-6 py-3">{@render composer('Send', send, false)}</div>
		{:else}
			<p class="m-auto text-[13px] text-muted-foreground">Pick a thread, or start a new one.</p>
		{/if}
	</section>
</div>

<!-- A row of the list: what it is, its title and when, then where it is and its last words; a dot when it waits. -->
{#snippet row(r: { query: string; current: boolean; testid: string; icon: IconName; title: string; sub: string; at?: string; dot?: 'warning' | 'danger' })}
	<a
		class="flex gap-3 border-b border-[var(--ds-line)] py-3 pr-4 pl-4 hover:bg-accent aria-[current=page]:bg-accent"
		href="{resolve('/inbox')}?{r.query}"
		aria-current={r.current ? 'page' : undefined}
		data-testid={r.testid}
	>
		<span class="mt-0.5 flex-none text-muted-foreground"><Icon name={r.icon} size={15} /></span>
		<span class="flex min-w-0 flex-1 flex-col gap-1">
			<span class="flex items-center gap-2">
				<span class="min-w-0 flex-1 truncate text-[13.5px] {r.dot ? 'font-semibold text-foreground' : 'text-muted-foreground'}">{r.title}</span>
				{#if r.at}<time class="flex-none text-[12px] text-muted-foreground" datetime={r.at} title={time(r.at)}>{short(now - Date.parse(r.at))}</time>{/if}
				{#if r.dot}<span class="size-[7px] flex-none rounded-full {r.dot === 'danger' ? 'bg-[var(--ds-danger)]' : 'bg-[var(--ds-warning)]'}" title={r.dot === 'danger' ? 'CI is red' : 'Waits for you'}></span>{/if}
			</span>
			<span class="truncate text-[12px] text-muted-foreground">{r.sub}</span>
		</span>
	</a>
{/snippet}

{#snippet composer(label: string, go: () => Promise<void>, blocked: boolean)}
	<div class="flex flex-col gap-2">
		<Editor bind:value={body} label="Message" placeholder="Markdown. Link issues, PRs, goals and sessions. @ tags a session." height={120} autofocus={false} onkey={mentionKey} />
		{#if choices.length}
			<ul class="flex flex-col rounded-[var(--ds-radius)] border border-border bg-popover p-1" role="listbox" aria-label="Sessions to tag">
				{#each choices as s, i (s.id)}
					<li role="option" aria-selected={i === active}>
						<!-- mousedown: the editor keeps its focus, so typing goes on after the pick -->
						<button type="button" tabindex="-1" class="{menuItem} {i === active ? 'bg-accent text-accent-foreground' : ''}" onmousedown={(e) => (e.preventDefault(), pickMention(s))}
							>@{sessionName(s)}</button
						>
					</li>
				{/each}
			</ul>
		{/if}
		<div class="flex flex-wrap items-center gap-1" role="group" aria-label="Tag sessions">
			{#each taggable as s (s.id)}
				{@const twin = taggable.some((o) => o.id !== s.id && sessionName(o) === sessionName(s))}
				<button type="button" class={btn('ghost')} aria-pressed={tags.includes(s.id)} aria-label="@{sessionName(s)}{twin ? ` · ${kindLabel(s.kind)}` : ''}" title={sessionName(s)} onclick={() => toggle(s.id)}
					>@{tagLabel(sessionName(s), kindLabel(s.kind), twin)}</button
				>
			{:else}
				<span class="text-[12px] text-muted-foreground">No running session to tag.</span>
			{/each}
		</div>
		<button type="button" class="{btn()} self-start" disabled={busy || blocked || !body.trim()} onclick={go}>{label}</button>
	</div>
{/snippet}
