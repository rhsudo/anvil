<!--
	One issue on a computer: a reading column with the issue and its timeline, and its properties, goal, pull requests and
	queue in a panel beside it. Its behaviour is state.svelte.ts's.
-->
<script lang="ts">
	import { resolve } from '$app/paths';
	import { btn, Checkbox, Copyable, Icon, IconButton, input, PanelSection, press, PRTabs, SelectField, SplitButton, tag, toneText, toolbar, toolbarSpacer } from '@anvil/design-system';
	import { agentKey } from '#lib/agents.ts';
	import BackLink from '#lib/BackLink.svelte';
	import { goalWords } from '#lib/board.ts';
	import { fences } from '#lib/diagrams/fences.ts';
	import { compact, short } from '#lib/duration.ts';
	import Editor from '#lib/Editor.svelte';
	import IssueActions from '#lib/IssueActions.svelte';
	import IssueEdit from '#lib/IssueEdit.svelte';
	import IssueState from '#lib/IssueState.svelte';
	import { assistant } from '#lib/mode.svelte.ts';
	import PiModel from '#lib/PiModel.svelte';
	import Stats from '#lib/Stats.svelte';
	import Title from '#lib/Title.svelte';
	import { ICONS, STATE_TONES, STATE_WORDS } from './activity.ts';
	import type { IssuePage } from './state.svelte.ts';

	let { view }: { view: IssuePage } = $props();

	const { got, error, streamError, goals, live, approved, startable, workable, oneShots, mode, starter, openPr, busy } = $derived(view);
	const { place, queuedOneShot, runningGoal, readerMerges, picked, agentOptions, linking, localPrs, copied, views, byState, newest, groups, commenting } = $derived(view);

	/** The issue whose title and text are being edited: another one never opens in its editor. */
	let editing = $state('');
	/** The comment editor opens on request: it takes focus when it mounts, which would scroll the page to it. */
	let commentOpen = $state(false);
	async function comment() {
		if (await view.addComment()) commentOpen = false;
	}

	// The split button's choices: set up a goal or one-shot it, with which CLI, and (one-shot only) a PR at start.
	const startLabel = $derived(`${mode === 'setup' ? 'Set up goal' : 'One-shot'} with ${starter.label()}`);
	const chosen = (on: boolean) => (on ? '✓' : undefined);
	const startItems = $derived([
		{ caption: 'Mode' },
		...(view.bug ? [] : [{ label: 'Set up goal', hint: chosen(mode === 'setup'), onselect: () => (view.picks = 'setup') }]),
		{ label: 'One-shot', hint: chosen(mode === 'oneshot'), onselect: () => (view.picks = 'oneshot') },
		{ caption: 'CLI' },
		{ label: starter.label('claude'), hint: chosen(starter.cli === 'claude'), onselect: () => (starter.cli = 'claude') },
		{ label: 'pi', hint: chosen(starter.cli === 'pi'), onselect: () => (starter.cli = 'pi') },
		...(mode === 'oneshot' ? [{ separator: true }, { label: 'Open PR at start', hint: openPr ? 'on' : 'off', onselect: () => (view.openPr = !openPr) }] : [])
	]);

	/** A section's header: tinted, with a border under it, as the guide's and the goal's. */
	const caption = 'text-[13px] text-muted-foreground';
	/** A section of the reading column, and of the properties panel: quiet headings, no bands. */
	const sectionHead = 'm-0 text-[13px] font-medium text-muted-foreground';
	const propLabel = 'text-[13px] text-muted-foreground';
	/** A comment's avatar: its author's first letter. */
	const initial = (by: string) => by.charAt(0).toUpperCase();
	/** A short date and time; the full one is the title. */
	const when = (at: number) => new Date(at).toLocaleString(undefined, { month: 'short', day: 'numeric', hour: 'numeric', minute: '2-digit' });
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
				<IconButton icon="copy" label={copied ? 'Copied' : 'Copy as Markdown'} onclick={view.copyMarkdown} />
				{#if got.issue.archivedMs}<IconButton icon="refresh" label="Unarchive" disabled={busy} onclick={press(view.unarchive)} />{:else}<IconButton icon="archive" label="Archive" disabled={busy} onclick={press(view.archive)} />{/if}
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
							{#if view.deferred}<span class="{tag} self-start" data-testid="issue-deferred" title="The point of contact deferred it: the queue runs past its red commit">deferred</span>{/if}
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
						<IssueActions issue={i} onchange={view.changed} />
						{#if i.state}<IssueState issue={i} />{/if}
						{#if workable}<button type="button" class="{btn('default')} w-fit" disabled={busy} onclick={press(view.startWork)} title="A worktree on a new branch for this issue, with a shell there">Start work</button>{/if}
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
									{#if starter.cli === 'pi'}<PiModel bind:value={starter.piModel} disabled={busy} />{/if}
									<div class="w-fit"><SplitButton label={startLabel} items={startItems} disabled={busy} onclick={press(view.start)} /></div>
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
									<li data-testid="issue-link"><a class="{tag} hover:bg-accent hover:underline" href={view.prHref(l)}>{l.url.startsWith('local:') ? 'Local PR' : l.repo}#{l.number}</a></li>
								{/each}
								<li><button type="button" class={btn('ghost')} aria-pressed={linking} onclick={view.openLinking}>+ Link PR</button></li>
							</ul>
							{#if linking}
								{#if localPrs.length}
									<ul class="m-0 flex list-none flex-col gap-1 pl-0" aria-label="Open Local PRs">
										{#each localPrs as p (p.url)}
											<li><button type="button" class="{btn('ghost')} w-full justify-start" data-testid="local-pr-choice" disabled={busy} onclick={press(() => view.linkPr(p.url))}>#{p.number} {p.title} <span class="text-muted-foreground">{p.head}</span></button></li>
										{/each}
									</ul>
								{/if}
								<form
									class="flex flex-wrap gap-2"
									onsubmit={press(() => view.linkPr())}
								>
									<input class="{input} w-full" aria-label="Pull request url" placeholder="A Local PR above, or a PR's page on Forgejo. The issue closes when all its PRs have merged." bind:value={view.prUrl} {@attach (el: HTMLInputElement) => el.focus()} />
									<button type="submit" class={btn('primary')} disabled={busy || !view.prUrl.trim()}>Link PR</button>
									<button type="button" class={btn('ghost')} onclick={() => ((view.linking = false), (view.prUrl = ''))}>Cancel</button>
								</form>
							{/if}
						</section>
					</PanelSection>
					{#if got.stats?.timeline.length}
						<section aria-label="Stats" class="-mx-6 -my-2">
							<Stats stats={got.stats} tones={STATE_TONES} words={STATE_WORDS} />
						</section>
					{/if}
					{#if workable}
						<PanelSection title="Queue" id="issue.queue">
							<div class="flex flex-col gap-2.5" role="group" aria-label="Queue">
								{#if place >= 0}<a data-testid="queued" class="{caption} hover:text-foreground" href={resolve('/work')}>{place === 0 ? 'Running from the work queue' : `Queued: ${place === 1 ? 'next' : `number ${place}`} in its repository`}{queuedOneShot && assistant() ? ', as a one-shot' : ''}</a>{/if}
								{#if view.groomed}<p class="m-0 {caption}" data-testid="issue-groomed">Ready for work: {view.groomed}</p>{/if}
								<div class="flex flex-wrap items-center gap-1.5">
									{#if !i.ready}<button type="button" class={btn('secondary')} disabled={busy} onclick={press(() => view.markReady(true))}>Mark ready for work</button>{/if}
									{#if !i.ready && runningGoal}<a data-testid="still-running" class="{caption} hover:text-foreground hover:underline" href="{resolve('/local/goal')}?id={encodeURIComponent(runningGoal)}">Still running: end its goal to stop it</a>{/if}
									{#if (i.ready || place >= 0) && place < 0}
										<!-- An approved goal runs as it is when its turn comes. -->
										{#if approved}
											<button type="button" class={btn('secondary')} disabled={busy} onclick={press(() => view.enqueue(false))}>Queue</button>
											<button type="button" class={btn('ghost')} disabled={busy} onclick={press(() => view.enqueue(true))}>Queue next</button>
										{/if}
										{#if oneShots && !live && assistant()}<button type="button" class={btn('ghost')} title="One group, no interview or facts" disabled={busy} onclick={press(() => view.enqueue(false, true))}>Queue as one-shot</button>{/if}
									{/if}
									{#if i.ready}<button type="button" class={btn('ghost')} title="Only an issue marked ready can be queued" disabled={busy} onclick={press(() => view.markReady(false))}>Not ready</button>{/if}
								</div>
								{#if i.ready && place < 0 && !approved && !oneShots && assistant()}<p class="m-0 {caption}" data-testid="queue-needs-goal">A Work or Idea issue queues once you have set up its goal: its interview, facts and plan.</p>{/if}
								{#if i.ready || place >= 0}
									<Checkbox
										full
										class={caption}
										title="You merge its PR, never the point of contact"
										checked={readerMerges}
										onchange={view.setReaderMerges}>I merge this one</Checkbox
									>
									<!-- A running item's agent is set; a pool run clears the pick. -->
									{#if assistant()}
										<div class="grid min-h-8 grid-cols-[76px_minmax(0,1fr)] items-center gap-x-3">
											<span class={propLabel}>Agent</span>
											<SelectField ariaLabel="Agent" quiet disabled={place === 0} value={picked ? agentKey(picked) : ''} options={agentOptions} onchange={view.pickAgent} />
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
								<div class="min-w-0 flex-1"><PRTabs label="Activity" bind:value={view.shows} items={views} /></div>
								<button type="button" class="{btn('ghost')} h-7" aria-pressed={byState} title="Group the activity by the state the issue was in" onclick={() => (view.byState = !byState)}>Status</button>
								<button type="button" class="{btn('ghost')} h-7" onclick={() => (view.newest = !newest)}>{newest ? 'Newest first' : 'Oldest first'}</button>
							</div>
							{#if commentOpen}
								<form
									class="flex flex-col gap-2"
									onsubmit={press(comment)}
								>
									<Editor bind:value={view.comment} label="Comment on the issue" placeholder="Comment (markdown)" />
									<div class="flex gap-2">
										<button type="submit" class={btn('primary')} disabled={commenting || !view.comment.trim()}>Comment</button>
										<button type="button" class={btn('ghost')} onclick={() => ((commentOpen = false), (view.comment = ''))}>Cancel</button>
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
