<!-- The Inbox on a computer: the list on the left, what is open on the right. Its behaviour is state.svelte.ts's. -->
<script lang="ts">
	import { resolve } from '$app/paths';
	import { btn, EmptyState, Icon, iconBtn, input, menuItem, press, SelectField, tag, type IconName } from '@anvil/design-system';
	import { clock, short } from '#lib/duration.ts';
	import Editor from '#lib/Editor.svelte';
	import { assistant } from '#lib/mode.svelte.ts';
	import SessionPanels from '#lib/SessionPanels.svelte';
	import Title from '#lib/Title.svelte';
	import { folderName, sessionName } from '#lib/terminals.svelte.ts';
	import { author, markOf, type Inbox, type InboxRow } from './state.svelte.ts';

	let { inbox }: { inbox: Inbox } = $props();

	const { thread, step, ci, proposal } = $derived(inbox);
	const ICON: Record<InboxRow['kind'], IconName> = { proposal: 'file', step: 'check', ci: 'alert', thread: 'chat' };
	/** What the open pane is called, without a name of its own. */
	const NAME: Partial<Record<Inbox['kind'], string>> = { proposal: 'Proposal', step: 'Manual step', ci: 'Red CI', new: 'New thread' };
	const time = (iso: string) => new Date(iso).toLocaleString();
	const caption = 'px-4 pt-3 pb-1 text-[11.5px] font-medium tracking-wide text-muted-foreground uppercase';
</script>

<Title page="Inbox" />
<div class="grid h-full min-h-0 grid-cols-[minmax(280px,380px)_1fr]">
	<aside class="flex min-h-0 flex-col border-r border-[var(--ds-line)]" aria-label="Threads">
		<header class="flex h-11 flex-none items-center gap-1 border-b border-[var(--ds-line)] pr-2 pl-4">
			<h1 class="m-0 text-[14px] font-semibold">{inbox.showClosed ? 'Closed' : 'Inbox'}</h1>
			<span class="ml-1 font-mono text-[12px] text-muted-foreground" data-testid="inbox-count">{inbox.waiting.length + inbox.threads.length}</span>
			<span class="flex-1"></span>
			{#if inbox.repos.length > 1}
				<div class="w-40">
					<SelectField ariaLabel="Repository" bind:value={inbox.repoFilter} options={inbox.repoOptions} />
				</div>
			{:else}
				<!-- One repository: nothing to filter, but the control stays where the reader expects it. -->
				<div class="hidden"><SelectField ariaLabel="Repository" bind:value={inbox.repoFilter} options={inbox.repoOptions} /></div>
			{/if}
			<button type="button" class={iconBtn} aria-pressed={inbox.showClosed} aria-label="Closed" title={inbox.showClosed ? 'Back to open threads' : 'Closed threads'} onclick={() => (inbox.showClosed = !inbox.showClosed)}
				><Icon name="archive" size={15} /></button
			>
			<a class={iconBtn} href="{resolve('/inbox')}?new" aria-label="New thread" title="New thread"><Icon name="plus" size={15} /></a>
		</header>
		<ul class="min-h-0 flex-1 overflow-auto">
			{#if inbox.waiting.length}
				<li class={caption}>Waiting for you</li>
				{#each inbox.waiting as r (r.kind + r.id)}
					<li>{@render row(r)}</li>
				{/each}
				<li class={caption}>Threads</li>
			{/if}
			{#each inbox.threads as r (r.id)}
				<li>{@render row(r)}</li>
			{:else}
				<li class="p-3">
					{#if inbox.showClosed}<EmptyState title="No closed threads" text="A thread you close, or one whose goal is done, is here until someone writes in it." />
					{:else}<EmptyState title="No threads" text="Start one, or wait for a session to write." />{/if}
				</li>
			{/each}
		</ul>
	</aside>

	<section class="flex min-h-0 flex-col overflow-auto" bind:this={inbox.pane} aria-label={inbox.proposalName ?? NAME[inbox.kind] ?? thread?.subject ?? 'Thread'}>
		{#if inbox.error}<p role="alert" class="m-3 text-[12.5px] text-[var(--ds-danger)]">{inbox.error}</p>{/if}
		{#if ci}
			<header class="flex flex-col gap-0.5 border-b border-[var(--ds-line)] p-3">
				<h2 class="text-[15px] font-semibold">CI red on {ci.target}</h2>
				<!-- eslint-disable-next-line svelte/no-navigation-without-resolve -- the PR or commit on Forgejo -->
				<a class="font-mono text-[10.5px] text-muted-foreground underline-offset-2 hover:underline" href={ci.url} target="_blank" rel="noreferrer"
					>{folderName(ci.repo)} · {ci.sha.slice(0, 10)} · <time datetime={ci.at}>{clock(ci.at, inbox.now)}</time> ↗</a
				>
			</header>
			<ol class="flex flex-col gap-2 p-3">
				{#each ci.failures as f, i (i)}
					<li class="flex flex-col gap-1 rounded-md border border-[var(--ds-line)] p-2.5" data-testid="ci-failure">
						<div class="flex flex-wrap items-center gap-2 text-[12.5px]">
							<span class="font-mono font-medium">{f.test || f.check}</span>
							{#if f.mark}<span class="rounded bg-muted px-1.5 font-mono text-[10.5px]" data-testid="ci-mark">{markOf(f.mark)}</span>{/if}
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
						disabled={inbox.busy}
						onclick={press(() => inbox.rerun(ci))}>Rerun</button
					>
				{:else}
					<p class="m-0 text-[12.5px] text-muted-foreground">Not every failure is a known flake: fix the cause, or file it as "Flaky …" with the test's name.</p>
				{/if}
				{#if inbox.rerunHow}<p class="m-0 text-[12.5px]" role="status">CI runs again ({inbox.rerunHow}): the card goes when it passes.</p>{/if}
			</div>
		{:else if inbox.kind === 'ci'}
			<p class="m-3 text-[12.5px] text-muted-foreground" data-testid="ci-green">{inbox.settled}</p>
		{:else if step}
			<!-- Shaped as a thread: the session's ask as its message, then the step to tick. -->
			<header class="flex flex-col gap-0.5 border-b border-[var(--ds-line)] p-3">
				<h2 class="text-[15px] font-semibold">Check step {step.stepId}: {step.text}</h2>
				<a class="font-mono text-[10.5px] text-muted-foreground underline-offset-2 hover:underline" href="{resolve('/local/goal')}?id={encodeURIComponent(step.goalId)}"
					>{folderName(step.repo)} · group {step.groupN}: {step.groupTitle} · {#if inbox.goalKeys[step.goalId]}<span data-testid="issue-key">{inbox.goalKeys[step.goalId]}</span> · {/if}{step.goalTitle}</a
				>
			</header>
			<ol class="flex flex-col gap-3 p-3">
				<li class="flex flex-col gap-1.5 rounded-md border border-[var(--ds-line)] p-2.5" data-testid="inbox-message">
					<div class="flex items-center gap-2 text-[12px]">
						{#if inbox.stepSession}
							<a class="font-medium underline-offset-2 hover:underline" href="{resolve('/local/terminal')}?id={encodeURIComponent(inbox.stepSession.id)}">{sessionName(inbox.stepSession)}</a>
						{:else}
							<span class="font-medium">Group {step.groupN}</span>
						{/if}
						<time class="font-mono text-[10.5px] text-muted-foreground" datetime={step.at}>{clock(step.at, inbox.now)}</time>
					</div>
					<div class="anvil-markdown text-[13px]">
						<!-- eslint-disable-next-line svelte/no-at-html-tags -- rendered and sanitized on the server (anvil_core::markdown) -->
						{@html step.askHtml}
					</div>
					<fieldset class="flex flex-col gap-1.5 rounded-md bg-muted/40 p-2">
						<legend class="text-[12.5px] font-medium">Step {step.stepId}: {step.text}</legend>
						<textarea class={input} rows="2" aria-label="What you checked" placeholder="What you checked (optional, goes in the PR)" bind:value={inbox.note}></textarea>
						<div>
							<button
								class={btn('primary')}
								disabled={inbox.busy}
								onclick={press(() => inbox.tick(step))}>Tick</button
							>
						</div>
					</fieldset>
				</li>
			</ol>
		{:else if inbox.kind === 'step'}
			<p class="m-3 text-[12.5px] text-muted-foreground" data-testid="step-ticked">{inbox.settled}</p>
		{:else if proposal}
			<header class="flex flex-col gap-0.5 border-b border-[var(--ds-line)] p-3">
				<h2 class="text-[15px] font-semibold">{inbox.proposalName}</h2>
				<a class="font-mono text-[10.5px] text-muted-foreground underline-offset-2 hover:underline" href="{resolve('/local/terminal')}?id={encodeURIComponent(proposal.s.id)}"
					>{folderName(proposal.s.repo)} · {sessionName(proposal.s)} · <time datetime={proposal.p.at}>{clock(proposal.p.at, inbox.now)}</time></a
				>
			</header>
		{:else if inbox.kind === 'proposal'}
			<p class="m-3 text-[12.5px] text-muted-foreground" data-testid="proposal-decided">{inbox.settled}</p>
		{/if}
		<!-- Kept while the proposal is open, decided or not: after an approval it holds the issue's Save and File. -->
		{#if inbox.proposalSession}
			<div class="flex min-h-0 flex-1 flex-col"><SessionPanels id={inbox.proposalSession.id} s={inbox.proposalSession} fill /></div>
		{:else if inbox.kind === 'proposal'}
			<!-- the session is gone: nothing more to show -->
		{:else if inbox.kind === 'new'}
			<div class="flex flex-col gap-2 p-3">
				<h2 class="text-[15px] font-semibold">New thread</h2>
				<div class="w-72">
					<SelectField ariaLabel="New thread's repository" bind:value={inbox.newRepo} options={inbox.newRepoOptions} />
				</div>
				<input class={input} aria-label="Subject" placeholder="Subject" bind:value={inbox.subject} />
				{@render composer('Start thread', inbox.start, !inbox.newRepo)}
			</div>
		{:else if thread}
			<header class="sticky top-0 z-10 flex items-center gap-2 border-b border-[var(--ds-line)] bg-background px-6 py-3">
				<div class="flex min-w-0 flex-1 flex-col gap-0.5">
					<h2 class="m-0 truncate text-[16px] font-semibold">{thread.subject}</h2>
					<span class="text-[12px] text-muted-foreground">{folderName(thread.repo)}{thread.closed ? ' · closed: writing here reopens it' : ''}</span>
					{#if inbox.settled}<span class="text-[12px] text-muted-foreground" data-testid="inbox-settled">{inbox.settled}</span>{/if}
				</div>
				{#if !thread.closed}
					<button
						type="button"
						class={btn('ghost')}
						disabled={inbox.busy}
						onclick={press(() => inbox.close(thread))}>Close</button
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
										>{#if inbox.goalKeys[m.goalId]}<span data-testid="issue-key">{inbox.goalKeys[m.goalId]}</span> · {/if}{m.goalTitle}</a
									>
								{/if}
							{/if}
							<time class="text-[12px] text-muted-foreground" datetime={m.at} title={time(m.at)}>{clock(m.at, inbox.now)}</time>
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
											aria-pressed={inbox.chose(m, q, o.id)}
											disabled={!!q.answer.length || inbox.busy}
											onclick={() => inbox.pick(m, q, o.id)}>{o.label}</button
										>
									{/each}
								</div>
							</fieldset>
						{/each}
						{#if m.questions.some((q) => !q.answer.length)}
							<button type="button" class="{btn()} self-start" disabled={inbox.busy} onclick={press(() => inbox.answer(m))}>Answer</button>
						{/if}
						{#if m.held}
							<div class="flex items-center gap-2 text-[12px] text-[var(--ds-warning)]">
								<span>Held: agents wrote 3 messages here since you did. It reaches no one until you OK it.</span>
								<button type="button" class={btn()} disabled={inbox.busy} onclick={press(() => inbox.release(m))}>Let it through</button>
							</div>
						{/if}
						</div>
					</li>
				{/each}
			</ol>
			<div class="sticky bottom-0 border-t border-[var(--ds-line)] bg-background px-6 py-3">{@render composer('Send', inbox.send, false)}</div>
		{:else if inbox.settled && inbox.kind === 'thread'}
			<p class="m-3 text-[12.5px] text-muted-foreground" data-testid="inbox-settled">{inbox.settled}</p>
		{:else if inbox.kind === 'nothing'}
			<p class="m-auto text-[13px] text-muted-foreground">Pick a thread, or start a new one.</p>
		{/if}
	</section>
</div>

<!-- A row of the list: what it is, its title and when, then where it is and its last words; a dot when it waits. -->
{#snippet row(r: InboxRow)}
	<a
		class="flex gap-3 border-b border-[var(--ds-line)] py-3 pr-4 pl-4 hover:bg-accent aria-[current=page]:bg-accent"
		href="{resolve('/inbox')}?{r.query}"
		aria-current={r.current ? 'page' : undefined}
		data-testid="inbox-{r.kind}"
	>
		<span class="mt-0.5 flex-none text-muted-foreground"><Icon name={ICON[r.kind]} size={15} /></span>
		<span class="flex min-w-0 flex-1 flex-col gap-1">
			<span class="flex items-center gap-2">
				<span class="min-w-0 flex-1 truncate text-[13.5px] {r.dot ? 'font-semibold text-foreground' : 'text-muted-foreground'}">{r.title}</span>
				{#if r.at}<time class="flex-none text-[12px] text-muted-foreground" datetime={r.at} title={time(r.at)}>{short(inbox.now - Date.parse(r.at))}</time>{/if}
				{#if r.dot}<span class="size-[7px] flex-none rounded-full {r.dot === 'danger' ? 'bg-[var(--ds-danger)]' : 'bg-[var(--ds-warning)]'}" title={r.dot === 'danger' ? 'CI is red' : 'Waits for you'}></span>{/if}
			</span>
			<span class="truncate text-[12px] text-muted-foreground">{r.sub}</span>
		</span>
	</a>
{/snippet}

{#snippet composer(label: string, go: () => Promise<unknown>, blocked: boolean)}
	<div class="flex flex-col gap-2">
		<Editor bind:value={inbox.body} label="Message" placeholder="Markdown. Link issues, PRs, goals and sessions. @ tags a session." height={120} autofocus={false} onkey={inbox.mentionKey} />
		{#if inbox.choices.length}
			<ul class="flex flex-col rounded-[var(--ds-radius)] border border-border bg-popover p-1" role="listbox" aria-label="Sessions to tag">
				{#each inbox.choices as s, i (s.id)}
					<li role="option" aria-selected={i === inbox.active}>
						<!-- mousedown: the editor keeps its focus, so typing goes on after the pick -->
						<button type="button" tabindex="-1" class="{menuItem} {i === inbox.active ? 'bg-accent text-accent-foreground' : ''}" onmousedown={(e) => (e.preventDefault(), inbox.pickMention(s))}
							>@{s.name}</button
						>
					</li>
				{/each}
			</ul>
		{/if}
		<div class="flex flex-wrap items-center gap-1" role="group" aria-label="Tag sessions">
			{#each inbox.taggable as s (s.id)}
				<button type="button" class={btn('ghost')} aria-pressed={s.on} aria-disabled={s.always} aria-label="@{s.full}" title={s.title} onclick={() => inbox.toggleTag(s.id)}
					>@{s.label}</button
				>
			{:else}
				<span class="text-[12px] text-muted-foreground">No running session to tag.</span>
			{/each}
		</div>
		{#if inbox.unheard}<p class="text-[12px] text-[var(--ds-warning)]" role="status">No session gets this reply: tag one.</p>{/if}
		<button type="button" class="{btn()} self-start" disabled={inbox.busy || blocked || !inbox.body.trim()} onclick={press(go)}>{label}</button>
	</div>
{/snippet}
