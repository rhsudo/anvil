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
	import { onMount, untrack } from 'svelte';
	import { page } from '$app/state';
	import { goto } from '$app/navigation';
	import { resolve } from '$app/paths';
	import { ConnectError } from '@connectrpc/connect';
	import { btn, input, menuItem, paneTitle, tag, EmptyState } from '@anvil/design-system';
	import Editor from '#lib/Editor.svelte';
	import SessionPanels from '#lib/SessionPanels.svelte';
	import { proposals } from '#lib/issues.svelte.ts';
	import { goal, inbox, issue, local } from '#lib/api.ts';
	import { inboxList } from '#lib/inbox.svelte.ts';
	import { mentionAt, mentionCandidates, stillShut, tagLabel } from '#lib/mentions.ts';
	import { folderName, kindLabel, sessionName, sessions } from '#lib/terminals.svelte.ts';
	import type { InboxMessage, InboxQuestion } from '../../client/anvil/v1/inbox_pb.ts';

	const selected = $derived(page.url.searchParams.get('thread') ?? '');
	// A proposal opened from its row: the proposing session's id.
	const opened = $derived(page.url.searchParams.get('proposal') ?? '');
	const creating = $derived(page.url.searchParams.has('new'));
	// A manual step opened from its row: `<goal id> <step id>`.
	const stepKey = (s: { goalId: string; stepId: string }) => `${s.goalId} ${s.stepId}`;
	const openedStep = $derived(page.url.searchParams.get('step') ?? '');
	const step = $derived(inboxList.steps.find((s) => stepKey(s) === openedStep));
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
		proposals.list.flatMap((p) => {
			const s = sessionOf(p.sessionId);
			return s ? [{ p, s }] : [];
		})
	);
	const repos = $derived(
		[...new Set([...added.map((r) => r.path), ...inboxList.threads.map((t) => t.repo), ...asked.map((a) => a.s.repo), ...inboxList.steps.map((s) => s.repo), ...inboxList.ci.map((c) => c.repo)])]
			.filter(Boolean)
			.sort((a, b) => folderName(a).localeCompare(folderName(b)))
	);
	const shown = $derived(inboxList.threads.filter((t) => inRepo(t.repo) && t.closed === showClosed));
	const askedShown = $derived(asked.filter((a) => inRepo(a.s.repo)));
	const stepsShown = $derived(inboxList.steps.filter((s) => inRepo(s.repo)));
	const ciShown = $derived(inboxList.ci.filter((c) => inRepo(c.repo)));
	const MARK: Record<string, string> = { touched: 'touched by the change', flake: 'known flake' };
	const proposal = $derived(asked.find((a) => a.p.sessionId === opened));
	const openedSession = $derived(opened ? sessionOf(opened) : undefined);
	const KIND: Record<string, string> = { issue: 'Issue', interview: 'Interview', facts: 'Facts', plan: 'Plan', draft: 'Plan', verify: 'Verify correction', itsaplan: 'itsaplan write' };
	const proposalName = $derived(proposal ? `${KIND[proposal.p.kind] ?? 'Proposal'}: ${proposal.p.title || sessionName(proposal.s)}` : undefined);
	const thread = $derived(inboxList.threads.find((t) => t.id === selected));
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
	// Only running agent sessions can be tagged.
	const taggable = $derived(sessions.list.filter((s) => s.running && s.kind !== 'shell'));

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
</script>

<div class="grid h-full min-h-0 grid-cols-[minmax(260px,340px)_1fr]">
	<aside class="flex min-h-0 flex-col border-r border-[var(--ds-line)]" aria-label="Threads">
		<div class={paneTitle}>Inbox</div>
		<div class="flex items-center gap-1.5 p-2">
			<select class="{input} w-auto min-w-0 flex-1" aria-label="Repository" bind:value={repoFilter}>
				<option value="">All repositories</option>
				{#each repos as r (r)}<option value={r}>{folderName(r)}</option>{/each}
			</select>
			<button type="button" class={btn('ghost')} aria-pressed={showClosed} onclick={() => (showClosed = !showClosed)}>Closed</button>
			<a class={btn()} href="{resolve('/inbox')}?new">New thread</a>
		</div>
		<ul class="min-h-0 flex-1 overflow-auto">
			{#if askedShown.length || stepsShown.length || ciShown.length}
				<li class="px-3 pt-2 pb-1 font-mono text-[10.5px] tracking-wide text-muted-foreground uppercase">Waiting for you</li>
				{#each askedShown as a (a.p.sessionId)}
					<li>
						<a
							class="flex flex-col gap-0.5 border-b border-[var(--ds-line)] px-3 py-2 hover:bg-accent aria-[current=page]:bg-accent"
							href="{resolve('/inbox')}?proposal={encodeURIComponent(a.p.sessionId)}"
							aria-current={a.p.sessionId === opened ? 'page' : undefined}
							data-testid="inbox-proposal"
						>
							<span class="flex items-center gap-1.5">
								<span class="size-[7px] flex-none rounded-full bg-[var(--ds-warning)]" title="Waits for you"></span>
								<span class="truncate text-[13px] font-medium">{KIND[a.p.kind] ?? 'Proposal'}: {a.p.title || sessionName(a.s)}</span>
							</span>
							<span class="truncate font-mono text-[10.5px] text-muted-foreground">{folderName(a.s.repo)} · {sessionName(a.s)}</span>
						</a>
					</li>
				{/each}
				{#each stepsShown as s (stepKey(s))}
					<li>
						<a
							class="flex flex-col gap-0.5 border-b border-[var(--ds-line)] px-3 py-2 hover:bg-accent aria-[current=page]:bg-accent"
							href="{resolve('/inbox')}?step={encodeURIComponent(stepKey(s))}"
							aria-current={stepKey(s) === openedStep ? 'page' : undefined}
							data-testid="inbox-step"
						>
							<span class="flex items-center gap-1.5">
								<span class="size-[7px] flex-none rounded-full bg-[var(--ds-warning)]" title="Waits for you"></span>
								<span class="truncate text-[13px] font-medium">Check step {s.stepId}: {s.text}</span>
							</span>
							<span class="truncate font-mono text-[10.5px] text-muted-foreground">{folderName(s.repo)} · group {s.groupN} of {s.goalTitle}</span>
						</a>
					</li>
				{/each}
				{#each ciShown as c (c.id)}
					<li>
						<a
							class="flex flex-col gap-0.5 border-b border-[var(--ds-line)] px-3 py-2 hover:bg-accent aria-[current=page]:bg-accent"
							href="{resolve('/inbox')}?ci={encodeURIComponent(c.id)}"
							aria-current={c.id === openedCi ? 'page' : undefined}
							data-testid="inbox-ci"
						>
							<span class="flex items-center gap-1.5">
								<span class="size-[7px] flex-none rounded-full bg-[var(--ds-danger)]" title="CI is red"></span>
								<span class="truncate text-[13px] font-medium">CI red on {c.target}: {c.failures.length} {c.failures.length === 1 ? 'failure' : 'failures'}</span>
							</span>
							<span class="truncate font-mono text-[10.5px] text-muted-foreground">{folderName(c.repo)} · {c.sha.slice(0, 10)}</span>
						</a>
					</li>
				{/each}
				<li class="px-3 pt-2 pb-1 font-mono text-[10.5px] tracking-wide text-muted-foreground uppercase">Threads</li>
			{/if}
			{#each shown as t (t.id)}
				{@const last = t.messages.at(-1)}
				<li>
					<a
						class="flex flex-col gap-0.5 border-b border-[var(--ds-line)] px-3 py-2 hover:bg-accent aria-[current=page]:bg-accent"
						href="{resolve('/inbox')}?thread={encodeURIComponent(t.id)}"
						aria-current={t.id === selected ? 'page' : undefined}
						data-testid="inbox-thread"
					>
						<span class="flex items-center gap-1.5">
							{#if t.waiting}<span class="size-[7px] flex-none rounded-full bg-[var(--ds-warning)]" title="Waits for you"></span>{/if}
							<span class="truncate text-[13px] font-medium">{t.subject}</span>
						</span>
						<span class="truncate font-mono text-[10.5px] text-muted-foreground">
							{folderName(t.repo)} · {last ? author(last) : ''}
						</span>
					</a>
				</li>
			{:else}
				<li class="p-3">
					{#if showClosed}<EmptyState title="No closed threads" text="A thread you close, or one whose goal is done, is here until someone writes in it." />
					{:else}<EmptyState title="No threads" text="Start one, or wait for a session to write." />{/if}
				</li>
			{/each}
		</ul>
	</aside>

	<section class="flex min-h-0 flex-col overflow-auto" aria-label={proposalName ?? (opened ? 'Proposal' : openedStep ? 'Manual step' : openedCi ? 'Red CI' : creating ? 'New thread' : (thread?.subject ?? 'Thread'))}>
		{#if error}<p role="alert" class="m-3 text-[12.5px] text-[var(--ds-danger)]">{error}</p>{/if}
		{#if ci}
			<header class="flex flex-col gap-0.5 border-b border-[var(--ds-line)] p-3">
				<h2 class="text-[15px] font-semibold">CI red on {ci.target}</h2>
				<!-- eslint-disable-next-line svelte/no-navigation-without-resolve -- the PR or commit on Forgejo -->
				<a class="font-mono text-[10.5px] text-muted-foreground underline-offset-2 hover:underline" href={ci.url} target="_blank" rel="noreferrer"
					>{folderName(ci.repo)} · {ci.sha.slice(0, 10)} · {time(ci.at)} ↗</a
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
						<time class="font-mono text-[10.5px] text-muted-foreground" datetime={step.at}>{time(step.at)}</time>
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
					>{folderName(proposal.s.repo)} · {sessionName(proposal.s)}</a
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
				<select class="{input} w-auto" aria-label="New thread's repository" bind:value={newRepo}>
					<option value="" disabled>Repository…</option>
					{#each added as r (r.path)}<option value={r.path}>{r.name}</option>{/each}
				</select>
				<input class={input} aria-label="Subject" placeholder="Subject" bind:value={subject} />
				{@render composer('Start thread', start, !newRepo)}
			</div>
		{:else if thread}
			<header class="flex items-start gap-2 border-b border-[var(--ds-line)] p-3">
				<div class="flex min-w-0 flex-1 flex-col gap-0.5">
					<h2 class="text-[15px] font-semibold">{thread.subject}</h2>
					<span class="font-mono text-[10.5px] text-muted-foreground">{folderName(thread.repo)}{thread.closed ? ' · closed: writing here reopens it' : ''}</span>
				</div>
				{#if !thread.closed}
					{@const id = thread.id}
					<button type="button" class={btn('ghost')} disabled={busy} onclick={() => run(() => inbox.closeThread({ threadId: id }))}>Close</button>
				{/if}
			</header>
			<ol class="flex flex-col gap-3 p-3">
				{#each thread.messages as m (m.id)}
					<li class="flex flex-col gap-1.5 rounded-md border border-[var(--ds-line)] p-2.5" data-testid="inbox-message">
						<div class="flex items-center gap-2 text-[12px]">
							{#if m.author === 'reader'}
								<span class="font-medium">You</span>
							{:else}
								<a class="font-medium underline-offset-2 hover:underline" href="{resolve('/local/terminal')}?id={encodeURIComponent(m.sessionId)}">{m.sender || m.authorName}</a>
								{#if m.goalId}
									<a class="text-muted-foreground underline-offset-2 hover:underline" href="{resolve('/local/goal')}?id={encodeURIComponent(m.goalId)}"
										>{#if goalKeys[m.goalId]}<span data-testid="issue-key">{goalKeys[m.goalId]}</span> · {/if}{m.goalTitle}</a
									>
								{/if}
							{/if}
							<time class="font-mono text-[10.5px] text-muted-foreground" datetime={m.at}>{time(m.at)}</time>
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
					</li>
				{/each}
			</ol>
			<div class="border-t border-[var(--ds-line)] p-3">{@render composer('Send', send, false)}</div>
		{:else}
			<div class="p-6"><EmptyState title="Pick a thread" text="Or start a new one." /></div>
		{/if}
	</section>
</div>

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
