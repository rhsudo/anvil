<!--
	The Inbox on a phone: the list, or what is open, one at a time (the frame has Back and the title). Its behaviour is
	state.svelte.ts's.
-->
<script lang="ts">
	import { resolve } from '$app/paths';
	import { page } from '$app/state';
	import { Icon, PhoneCard, PhoneComposer, PhoneRow, PhoneSelect, PhoneSheet, PhoneTextField, phone, type IconName, press } from '@anvil/design-system';
	import { clock, short } from '#lib/duration.ts';
	import { assistant } from '#lib/mode.svelte.ts';
	import PhoneProposal from '#lib/proposals/PhoneProposal.svelte';
	import TopBar from '#lib/shell/TopBar.svelte';
	import Title from '#lib/Title.svelte';
	import { folderName, sessionName } from '#lib/terminals.svelte.ts';
	import { author, markOf, type Inbox, type InboxRow } from './state.svelte.ts';

	let { inbox }: { inbox: Inbox } = $props();

	const { thread, step, ci, proposalSession } = $derived(inbox);

	/** What + offers is open. */
	let adding = $state(false);

	/** What a card that waits is, and what its button says. */
	const CARD: Record<InboxRow['kind'], { icon: IconName; act: string }> = {
		proposal: { icon: 'file', act: 'Read it' },
		step: { icon: 'check', act: 'Check it' },
		ci: { icon: 'alert', act: 'See what failed' },
		thread: { icon: 'chat', act: 'Open it' }
	};
	// The threads that wait come first, as cards: with the rest that waits they are the tab's count.
	const cards = $derived([...inbox.waiting, ...inbox.threads.filter((t) => t.dot)]);
	const threads = $derived(inbox.threads.filter((t) => !t.dot));

	/** A thread opens at its newest message, and stays there while the reader is: as messages come, as the phone's keyboard opens, as the reply grows. */
	const atNewest = (el: HTMLElement) => {
		let there = true;
		const scrolled = () => (there = el.scrollHeight - el.scrollTop - el.clientHeight < 80);
		const resized = new ResizeObserver(() => {
			if (there) el.scrollTop = el.scrollHeight;
		});
		el.addEventListener('scroll', scrolled);
		for (const each of [el, ...el.children]) resized.observe(each);
		return () => {
			el.removeEventListener('scroll', scrolled);
			resized.disconnect();
		};
	};
	const link = '-my-2.5 inline-flex min-h-11 min-w-0 items-center';
	const quiet = 'px-4 pt-1 pb-3 font-sans text-[15px] text-muted-foreground';
</script>

{#snippet age(at?: string)}
	{#if at}<time class="flex-none text-[13px] leading-[1.5] text-muted-foreground" datetime={at}>{short(inbox.now - Date.parse(at))}</time>{/if}
{/snippet}

{#snippet failed()}
	{#if inbox.error}<p role="alert" class="flex-none px-4 py-2 font-sans text-[14px] text-[var(--ds-danger)]">{inbox.error}</p>{/if}
{/snippet}

<!-- The message box, under what scrolls: the @ list while an @ is typed, else the sessions to tag. -->
{#snippet composer(label: string, go: () => Promise<unknown>, blocked = false)}
	<div class="flex-none border-t border-border bg-sidebar pt-2">
		{@render failed()}
		{#if inbox.choices.length}
			<ul class="max-h-[176px] overflow-y-auto" aria-label="Sessions to tag">
				{#each inbox.choices as s (s.id)}
					<!-- mousedown: the text keeps the focus, so the phone's keyboard stays up. -->
					<li><button type="button" class={phone.row(true)} onmousedown={(e) => e.preventDefault()} onclick={() => inbox.pickMention(s)}>@{s.name}</button></li>
				{/each}
			</ul>
		{:else if inbox.taggable.length}
			<div class="flex gap-2 overflow-x-auto px-2.5 pb-2 [scrollbar-width:none] [&::-webkit-scrollbar]:hidden" role="group" aria-label="Tag sessions">
				{#each inbox.taggable as s (s.id)}
					<button type="button" class={phone.btn(s.on ? 'primary' : 'default', true)} aria-pressed={s.on} aria-disabled={s.always} aria-label="@{s.full}" title={s.title} onmousedown={(e) => e.preventDefault()} onclick={() => inbox.toggleTag(s.id)}>@{s.label}</button>
				{/each}
			</div>
		{/if}
		{#if inbox.unheard}<p class="px-4 pb-2 font-sans text-[13px] text-[var(--ds-warning)]" role="status">No session gets this reply: tag one.</p>{/if}
		<PhoneComposer {label} bind:value={inbox.body} sending={inbox.busy} {blocked} onsend={go} />
	</div>
{/snippet}

{#if inbox.kind === 'nothing'}
	<Title page="Inbox" />
	<TopBar>
		<button type="button" class={phone.iconBtn} aria-label="New" aria-haspopup="dialog" onclick={() => (adding = true)}><Icon name="plus" size={22} /></button>
	</TopBar>
	<PhoneSheet title="New" flush bind:open={adding}>
		<PhoneRow one title="New issue" icon="target" href={resolve('/new-issue')} />
		<PhoneRow one title="New message" icon="chat" href="{resolve('/inbox')}?new" onclick={() => (adding = false)} />
	</PhoneSheet>
	<div class="h-full overflow-y-auto">
		{@render failed()}
		{#if inbox.repos.length > 1}<PhoneSelect label="Repository" bind:value={inbox.repoFilter} options={inbox.repoOptions} />{/if}

		<section aria-label="Waiting for you">
			<div class={phone.caption}>
				<h2 class={phone.heading}>Waiting for you</h2>
				{#if cards.length}<span class={phone.heading}>{cards.length}</span>{/if}
			</div>
			{#if cards.length}
				<div class="flex flex-col gap-3 px-4 pt-1 pb-2">
					{#each cards as r (r.kind + r.id)}
						<PhoneCard ask>
							<div class="flex gap-3">
								<Icon name={CARD[r.kind].icon} size={22} class={r.dot === 'danger' ? 'text-[var(--ds-danger)]' : 'text-muted-foreground'} />
								<div class={phone.rowText}>
									<h3 class={phone.rowTitle}>{r.title}</h3>
									<p class={phone.rowSub}>{r.sub}</p>
								</div>
								{@render age(r.at)}
							</div>
							<a class="{phone.btn()} mt-3" href="{resolve('/inbox')}?{r.query}" aria-label="{CARD[r.kind].act}: {r.title}">{CARD[r.kind].act}</a>
						</PhoneCard>
					{/each}
				</div>
			{:else}
				<p class={quiet}>Nothing needs you.</p>
			{/if}
		</section>

		<section aria-label={inbox.showClosed ? 'Closed threads' : 'Threads'}>
			<div class="flex items-center justify-between px-4 pt-3 pb-1">
				<h2 class={phone.heading}>{inbox.showClosed ? 'Closed threads' : 'Threads'}</h2>
				<button type="button" class={phone.btn(inbox.showClosed ? 'primary' : 'default', true)} aria-pressed={inbox.showClosed} onclick={() => (inbox.showClosed = !inbox.showClosed)}>Closed</button>
			</div>
			{#each threads as r (r.id)}
				<PhoneRow title={r.title} sub={r.sub} href="{resolve('/inbox')}?{r.query}">
					{#snippet right()}{@render age(r.at)}{/snippet}
				</PhoneRow>
			{:else}
				<p class={quiet}>{inbox.showClosed ? 'A thread you close, or one whose goal is done, is here until someone writes in it.' : 'No other threads.'}</p>
			{/each}
		</section>
	</div>
{:else if thread}
	<Title page={thread.subject} />
	<TopBar sub="{folderName(thread.repo)}{thread.closed ? ' · closed: writing here reopens it' : ''}">
		{#if thread && !thread.closed}<button type="button" class={phone.btn('default', true)} disabled={inbox.busy} onclick={press(() => inbox.close(thread))}>Close</button>{/if}
	</TopBar>
	<div class="flex h-full flex-col">
		{#key thread.id}
		<div class="min-h-0 flex-1 overflow-y-auto" {@attach atNewest}>
		<ol aria-label="Messages">
			{#each thread.messages as m (m.id)}
				<li class="border-b border-border px-4 py-3.5 font-sans text-[15px] leading-[1.5]" data-testid="inbox-message">
					<div class="mb-1.5 flex flex-wrap items-baseline gap-x-2 text-[13px] text-muted-foreground">
						{#if m.sessionId}
							<a class="{link} font-semibold text-foreground" href="{resolve('/local/terminal')}?id={encodeURIComponent(m.sessionId)}">{author(m)}</a>
							{#if m.goalId && assistant()}
								<a class={link} href="{resolve('/local/goal')}?id={encodeURIComponent(m.goalId)}"><span class="truncate">{inbox.goalKeys[m.goalId] ? `${inbox.goalKeys[m.goalId]} · ` : ''}{m.goalTitle}</span></a>
							{/if}
						{:else}
							<b class="font-semibold text-foreground">{author(m)}</b>
						{/if}
						<time datetime={m.at}>{clock(m.at, inbox.now)}</time>
						{#if m.info}<span class={phone.tag()}>info</span>{/if}
					</div>
					<div class="anvil-markdown [overflow-wrap:anywhere]">
						<!-- eslint-disable-next-line svelte/no-at-html-tags -- rendered and sanitized on the server (anvil_core::markdown) -->
						{@html m.bodyHtml}
					</div>
					{#if m.tags.length}
						<p class="mt-2 text-[13px] text-muted-foreground">
							{#each m.tags as g, i (g.sessionId)}{i ? ', ' : ''}@{g.sessionName} ({g.delivered ? 'delivered' : 'waiting'}){/each}
						</p>
					{/if}
					{#each m.questions as q (q.id)}
						{@const open = !q.answer.length}
						<fieldset class="mt-3 flex min-w-0 flex-col gap-2.5">
							<legend class="mb-2 font-[550]">{q.prompt}</legend>
							{#each q.options as o (o.id)}
								<!-- One tap answers, unless the question takes several. -->
								<button
									type="button"
									class="{phone.btn(inbox.chose(m, q, o.id) ? 'primary' : 'default')} py-2 whitespace-normal!"
									aria-pressed={inbox.chose(m, q, o.id)}
									disabled={!open || inbox.busy}
									onclick={press(async () => {
										inbox.pick(m, q, o.id);
										if (!q.multiple) await inbox.answer(m, [q]);
									})}>{o.label}</button
								>
							{/each}
							{#if open && q.multiple}
								<button type="button" class={phone.btn('primary')} disabled={inbox.busy || !q.options.some((o) => inbox.chose(m, q, o.id))} onclick={press(() => inbox.answer(m, [q]))}>Answer</button>
							{/if}
						</fieldset>
					{/each}
					{#if m.held}
						<div class="mt-3 flex flex-col gap-2.5">
							<p class="text-[13px] text-[var(--ds-warning)]">Held: agents wrote 3 messages here since you did. It reaches no one until you OK it.</p>
							<button type="button" class={phone.btn()} disabled={inbox.busy} onclick={press(() => inbox.release(m))}>Let it through</button>
						</div>
					{/if}
				</li>
			{/each}
		</ol>
		</div>
		{/key}
		{#if inbox.settled}<p class="flex-none border-t border-border px-4 py-2 font-sans text-[13px] text-muted-foreground" data-testid="inbox-settled">{inbox.settled}</p>{/if}
		{@render composer('Write a reply', inbox.send)}
	</div>
{:else if inbox.kind === 'new'}
	<Title page="New message" />
	<div class="flex h-full flex-col">
		<div class="min-h-0 flex-1 overflow-y-auto">
			<PhoneSelect label="Repository" bind:value={inbox.newRepo} options={inbox.newRepoOptions} />
			<PhoneTextField label="Subject" bind:value={inbox.subject} />
		</div>
		{@render composer('Write a message', inbox.start, !inbox.newRepo)}
	</div>
{:else if step}
	<Title page="Check step {step.stepId}" />
	<TopBar sub="{folderName(step.repo)} · group {step.groupN}: {step.groupTitle}" />
	<div class="flex h-full flex-col">
		<div class="min-h-0 flex-1 overflow-y-auto">
			<div class="flex flex-col gap-2 border-b border-border px-4 py-3.5 font-sans text-[15px] leading-[1.5]">
				<h2 class="font-[550]">{step.text}</h2>
				<div class="flex flex-wrap items-baseline gap-x-3 text-[13px] text-muted-foreground">
					<a class={link} href="{resolve('/local/goal')}?id={encodeURIComponent(step.goalId)}"><span class="truncate">{inbox.goalKeys[step.goalId] ? `${inbox.goalKeys[step.goalId]} · ` : ''}{step.goalTitle}</span></a>
					{#if inbox.stepSession}<a class={link} href="{resolve('/local/terminal')}?id={encodeURIComponent(inbox.stepSession.id)}"><span class="truncate">{sessionName(inbox.stepSession)}</span></a>{/if}
					<time datetime={step.at}>{clock(step.at, inbox.now)}</time>
				</div>
				<div class="anvil-markdown [overflow-wrap:anywhere]" data-testid="step-ask">
					<!-- eslint-disable-next-line svelte/no-at-html-tags -- rendered and sanitized on the server (anvil_core::markdown) -->
					{@html step.askHtml}
				</div>
			</div>
			<PhoneTextField label="What you checked" help="Optional. It goes in the PR." multiline bind:value={inbox.note} />
		</div>
		<div class={phone.foot}>
			{@render failed()}
			<button type="button" class="{phone.btn('primary')} w-full" disabled={inbox.busy} onclick={press(() => inbox.tick(step))}>Tick</button>
		</div>
	</div>
{:else if ci}
	<Title page="CI red on {ci.target}" />
	<TopBar sub="{folderName(ci.repo)} · {ci.sha.slice(0, 10)}" />
	<div class="flex h-full flex-col">
		<div class="min-h-0 flex-1 overflow-y-auto">
			<ol class="flex flex-col gap-3 p-4" aria-label="Failures">
				{#each ci.failures as f, i (i)}
					<li>
						<PhoneCard>
							<h2 class="font-mono text-[14px] font-medium [overflow-wrap:anywhere]">{f.test || f.check}</h2>
							{#if f.mark}<p class="mt-2"><span class={phone.tag()}>{markOf(f.mark)}</span></p>{/if}
							{#if f.location}<p class="mt-2 font-mono text-[13px] [overflow-wrap:anywhere] text-muted-foreground">{f.location}</p>{/if}
							{#if f.error}<pre class="mt-2 font-mono text-[13px] whitespace-pre-wrap [overflow-wrap:anywhere]">{f.error}</pre>{/if}
						</PhoneCard>
					</li>
				{/each}
			</ol>
			{#if !ci.rerun}<p class={quiet}>Not every failure is a known flake: fix the cause, or file it as "Flaky …" with the test's name.</p>{/if}
		</div>
		<div class={phone.foot}>
			{@render failed()}
			{#if inbox.rerunHow}<p class="pb-2.5 font-sans text-[14px]" role="status">CI runs again ({inbox.rerunHow}): the card goes when it passes.</p>{/if}
			<div class={phone.btns}>
				<!-- eslint-disable-next-line svelte/no-navigation-without-resolve -- the PR or commit on Forgejo -->
				<a class={phone.btn()} href={ci.url} target="_blank" rel="noreferrer">Open {ci.target} <Icon name="external" size={16} /></a>
				{#if ci.rerun}<button type="button" class={phone.btn('primary')} disabled={inbox.busy} onclick={press(() => inbox.rerun(ci))}>Rerun</button>{/if}
			</div>
		</div>
	</div>
{:else if proposalSession}
	<Title page={inbox.proposalName ?? 'Proposal'} />
	<!-- Opened from the session's own page, it leads back there. -->
	<TopBar sub="{folderName(proposalSession.repo)} · {sessionName(proposalSession)}" back={page.url.searchParams.get('from') === 'session' ? `${resolve('/local/terminal')}?id=${encodeURIComponent(proposalSession.id)}` : undefined}>
		{#if proposalSession}<a class={phone.iconBtn} href="{resolve('/local/terminal')}?id={encodeURIComponent(proposalSession.id)}" aria-label="Open its session"><Icon name="terminal" size={22} /></a>{/if}
	</TopBar>
	{#key proposalSession.id}<PhoneProposal id={proposalSession.id} proposal={inbox.proposal?.p} settled={inbox.settled} />{/key}
{:else}
	<!-- What was open is settled, here or elsewhere, or the lists aren't in yet. -->
	<Title page="Inbox" />
	<p class="p-4 font-sans text-[15px] text-muted-foreground" data-testid="inbox-settled">
		{inbox.settled}
	</p>
{/if}
