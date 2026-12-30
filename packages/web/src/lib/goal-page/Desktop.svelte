<!--
	One goal on a computer: its state and links, the next step with its one action, its groups with their steps, and its
	record, with its properties in a panel beside them. Its behaviour is state.svelte.ts's.
-->
<script lang="ts">
	import { resolve } from '$app/paths';
	import { btn, Copyable, EmptyState, fieldLabel, IconButton, PanelSection, pill, press, PRTabs, SegmentedControl, SplitButton, tag, toneText, toolbar, toolbarSpacer } from '@anvil/design-system';
	import BackLink from '#lib/BackLink.svelte';
	import { GOAL_TONES, goalWords } from '#lib/board.ts';
	import Challenges from '#lib/Challenges.svelte';
	import { fences } from '#lib/diagrams/fences.ts';
	import Editor from '#lib/Editor.svelte';
	import { finishingText } from '#lib/finishing.ts';
	import { PRS } from '#lib/goalPrs.ts';
	import { STAGE_TONES, STAGE_WORDS } from '#lib/goalStages.ts';
	import GroupSteps from '#lib/GroupSteps.svelte';
	import HeldUp from '#lib/HeldUp.svelte';
	import { assistant, mode } from '#lib/mode.svelte.ts';
	import PhaseRow from '#lib/PhaseRow.svelte';
	import PiModel from '#lib/PiModel.svelte';
	import { localPr, prHref, prLabel } from '#lib/prLinks.ts';
	import QueueControls from '#lib/QueueControls.svelte';
	import SessionPanels from '#lib/SessionPanels.svelte';
	import { stallLabel } from '#lib/stall.ts';
	import Stats from '#lib/Stats.svelte';
	import { kindLabel, openSession, sessionName } from '#lib/terminals.svelte.ts';
	import Title from '#lib/Title.svelte';
	import { Mode } from '../../client/anvil/v1/settings_pb.ts';
	import { approvedDraft, counts, deciders, decision, KINDS, listOf, versionLabel } from './record.ts';
	import { canBeDone, goalLink, GROUP, type GoalPage } from './state.svelte.ts';

	let { view }: { view: GoalPage } = $props();

	const { id, got, g, error, unread, busy, checking, waitsFor, statTones, statWords, pickedN, picked, kinds, shownKind, versions, shownStage, adding, ending, merged, openPrs } = $derived(view);
	const { asked, says, byRepository, card, talksWith, issueKey, next, verb, ready, waiting, cli, startModel, continueModel, liveCli, copied, canEnd, canFollowUp, canPickPrs } = $derived(view);

	/** Below the next step: Progress (the groups, one shown at a time) or Decisions (the record, one kind at a time). */
	let tab = $state('progress');
	/** The picked group's summary, whole. */
	let more = $state(false);
	const kindItems = $derived([
		...kinds.map((k) => ({ id: k, label: `${KINDS[k] ?? k} ${(got?.stages ?? []).filter((s) => s.stage === k).length}` })),
		{ id: 'corrections', label: `Corrections ${got?.corrections.length ?? 0}` }
	]);
	const cliItems = $derived([
		{ caption: 'CLI' },
		...(['claude', 'pi'] as const).map((k) => ({ label: kindLabel(k), hint: cli === k ? '✓' : undefined, onselect: () => view.pickCli(k) }))
	]);

	const caption = 'text-[length:var(--type-control)] text-muted-foreground';
	const propLabel = 'text-[13px] text-muted-foreground';
	const propRow = 'grid min-h-8 grid-cols-[76px_minmax(0,1fr)] items-center gap-x-3 text-[13px]';
	/** The next-step card's rows: the words on the left, one action on the right; narrow, the action wraps under, whole. */
	const nextRow = 'flex flex-wrap items-center gap-x-6 gap-y-3 py-3.5';
	const nextWords = 'flex min-w-0 flex-1 basis-60 flex-col gap-0.5';
</script>

<Title page={g?.title ?? 'Goal'} />

{#if assistant()}
<div class="grid h-full min-h-0 grid-cols-[minmax(0,1fr)] grid-rows-[auto_minmax(0,1fr)]">
	<!-- A breadcrumb bar, as on the issue page: the title is the page's own heading, below; the goal's actions at its right. -->
	<div class={toolbar}>
		<BackLink list="/goals" />
		{#if view.issue}<span class="text-muted-foreground" aria-hidden="true">/</span><a class="text-[13px] underline {issueKey ? 'font-mono' : ''}" href="{resolve('/local/issue')}?id={encodeURIComponent(view.issue.id)}" title={view.issue.title}>{issueKey || 'Its issue'}</a>{/if}
		<span class={toolbarSpacer}></span>
		{#if waiting && checking === id}<span role="status" class="text-[13px] text-muted-foreground">Checking its pull requests…</span>{/if}
		{#if canFollowUp}
			<button type="button" class={btn('ghost')} disabled={busy} title="A New issue session; its saved issue goes next in this repository's work queue" onclick={press(view.followUp)}>Follow-up</button>
		{/if}
		{#if got && g}<div class="-mr-1 flex"><IconButton icon="copy" label={copied ? 'Copied' : 'Copy as Markdown'} onclick={view.copyMarkdown} /></div>{/if}
	</div>
	<div class="@container min-h-0 overflow-y-auto">
		{#if error || unread}<p role="alert" class="px-10 pt-3 text-[var(--ds-danger)]">{error || unread}</p>{/if}
		{#if got && g}
			<!-- The issue page's shape: the goal and its next step, the properties beside them, then its groups and record;
			     narrower (a terminal docked beside the page), one column in that order. -->
			<div class="grid min-h-full grid-cols-1 @3xl:grid-cols-[minmax(0,1fr)_340px] @3xl:grid-rows-[auto_1fr]">
				<div class="min-w-0 px-6 pt-8 pb-9 @3xl:col-start-1 @3xl:row-start-1 @3xl:px-10">
					<div class="mx-auto flex max-w-[1200px] flex-col gap-5">
						<h1 class="m-0 text-[24px] font-semibold leading-tight tracking-[-.01em]">{g.title}</h1>
						{#if g.phases.length}<PhaseRow phases={g.phases} />{/if}
						<!-- The one thing to do next, when there is one: what is happening on the left, its one action on the right
						     (a split button: Claude Code, pi in its menu); narrow, the action goes under the words, whole. -->
						{#if asked || (g.sessionId && g.progress === 'setup') || byRepository || got.waitingPrs.length || ready || next || g.endedReason || g.progress === 'ended' || g.progress === 'done'}
							<div class="flex flex-col divide-y divide-border rounded-lg border border-border bg-card px-4">
								{#if asked}
									<div class={nextRow}><div class={nextWords}><span class="text-[12px] text-muted-foreground">Waits on</span><a data-testid="goal-waits-on" class="text-[15px] {toneText('warn')} hover:underline" href="{resolve('/inbox')}?thread={encodeURIComponent(asked.id)}">{asked.subject}</a></div></div>
								{/if}
								{#if g.sessionId && g.progress === 'setup'}
									<div class={nextRow}>
										<div class={nextWords}>
											<span class="text-[12px] text-muted-foreground">Setting up</span><span class="text-[15px]">{says}</span>
											{#if g.stallSinceMs}<p class="m-0 text-[13px]" data-testid="goal-stall" role="status">{stallLabel(false, g.stallSinceMs)}</p>{/if}
										</div>
										<button type="button" class={btn('primary')} onclick={() => openSession(g.sessionId)}>Open the setup session</button>
									</div>
								{/if}
								{#if byRepository}
									<div class={nextRow} data-testid="goal-set-up-here">
										<div class={nextWords}><span class="text-[12px] text-muted-foreground">Setting up in the repository session</span><span class="text-[15px]">{says}</span></div>
										{#if card || talksWith}<button type="button" class={btn()} onclick={() => openSession(card?.sessionId ?? talksWith!.id)}>Open the repository session</button>{/if}
									</div>
								{/if}
								{#if got.waitingPrs.length}
									<div class={nextRow}>
										<div class={nextWords}><span class="text-[12px] text-muted-foreground">Waiting for their merge, oldest first</span>
											<p class="m-0 flex flex-wrap gap-x-3 text-[15px]" data-testid="goal-waiting-prs">{#each got.waitingPrs as url (url)}<!-- eslint-disable-next-line svelte/no-navigation-without-resolve -- the goal's PR on Forgejo -->
												<a class="text-[var(--ds-brand)] underline" href={localPr(url) ? prHref(url, resolve('/local/pr')) : url} target={localPr(url) ? undefined : '_blank'} rel="noreferrer">{localPr(url) ? 'Local PR' : 'PR'} {prLabel(url)}</a>{/each}</p>
										</div>
									</div>
								{/if}
								{#if ready}
									<div class={nextRow}>
										<div class={nextWords}><span class="text-[12px] text-muted-foreground">All groups complete</span>
											<!-- eslint-disable-next-line svelte/no-navigation-without-resolve -- the goal's PR on Forgejo -->
											<p class="m-0 text-[15px]" data-testid="goal-ready">{#if localPr(ready.prUrl)}<a class="text-[var(--ds-brand)] underline" href={prHref(ready.prUrl, resolve('/local/pr'))}>Local PR {prLabel(ready.prUrl)}</a>{:else}<a class="text-[var(--ds-brand)] underline" href={ready.prUrl} target="_blank" rel="noreferrer">PR {prLabel(ready.prUrl)}</a>{/if} · {says}</p>
											{#if g.stallSinceMs}<p class="m-0 text-[13px]" data-testid="goal-stall" role="status">{stallLabel(false, g.stallSinceMs)}</p>{/if}
										</div>
									</div>
								{/if}
								{#if next}
									<!-- The goal starts (or resumes) at its next group; each group that closes starts the next in the same session. -->
									<div class={nextRow} data-testid="goal-start">
										<div class={nextWords}><span class="text-[12px] text-muted-foreground">Next · group {next.n} of {got.groups.length}</span><span class="text-[15px]">{next.title}</span>
											<!-- Queueing is the usual next step, so Start comes second. -->
											{#if view.queueable}<div class="pt-2" role="group" aria-label="Queue"><QueueControls {view} /></div>{/if}</div>
										{#if g.startsSession}
											{#if cli === 'pi'}<PiModel bind:value={() => startModel, view.pickModel} disabled={busy} />{/if}
											<SplitButton variant={view.queueable ? 'secondary' : 'primary'} label="{verb} goal with {kindLabel(cli)}" items={cliItems} disabled={busy} onclick={press(() => view.startGroup(next.n))} />
										{:else}
											<button type="button" class={btn(view.queueable ? 'secondary' : 'primary')} disabled={busy} title="Goes on in the goal's work session" onclick={press(() => view.startGroup(next.n))}>{verb} goal with {kindLabel(liveCli)}</button>
										{/if}
									</div>
								{/if}
								{#if g.endedReason || g.progress === 'ended' || g.progress === 'done'}
									<div class={nextRow}>
										<div class={nextWords}><span class="text-[12px] text-muted-foreground">{g.progress === 'done' ? 'Done' : 'Ended here'}</span><span class="text-[15px]">{g.endedReason || 'Every group is in.'}</span></div>
										{#if g.progress === 'ended' || g.progress === 'done'}
											{#if cli === 'pi'}<PiModel bind:value={() => continueModel, view.pickModel} disabled={busy} />{/if}
											<SplitButton label="Continue as new goal with {view.continueLabel()}" items={cliItems} disabled={busy} onclick={press(view.continueGoal)} />
										{/if}
									</div>
								{/if}
							</div>
						{/if}
						{#if card}<div class="flex h-[75vh] flex-col" data-testid="goal-card"><SessionPanels id={card.sessionId} fill /></div>{/if}
					</div>
				</div>

				<aside aria-label="Properties" class="flex flex-col gap-6 border-y border-border px-5 py-5 @3xl:col-start-2 @3xl:row-span-2 @3xl:row-start-1 @3xl:border-y-0 @3xl:border-l">
					<PanelSection title="Properties" id="goal.properties">
						<div class="flex flex-col">
							<div class={propRow}><span class={propLabel}>State</span><span><span data-testid="goal-state" class={pill(GOAL_TONES[g.state])}>{goalWords(g.state)}</span></span></div>
							<div class={propRow}>
								<span class={propLabel}>Issue</span>
								<a class="group/l flex min-w-0 items-baseline gap-1.5 py-1" href="{resolve('/local/issue')}?id={encodeURIComponent(g.issueId)}" aria-label="Issue: {g.issueTitle}"
									>{#if issueKey}<span class="font-mono text-[12px] text-muted-foreground" data-testid="issue-key">{issueKey}</span>{/if}<span class="line-clamp-2 group-hover/l:underline">{g.issueTitle}</span></a
								>
							</div>
							<div class={propRow}><span class={propLabel}>Folder</span><span class="min-w-0 truncate font-mono text-[12px]" title={g.cwd}>{g.cwd}</span></div>
							{#if got.groups.length > 1}
								<div class="{propRow} gap-y-1.5" data-testid="goal-prs">
									<span class={propLabel}>PRs</span>
									{#if canPickPrs}
										<!-- A change reaches the groups not started; the others keep the PR they have. -->
										<!-- Under its label: beside it, the panel is too narrow for both choices. -->
										<span class="col-span-2 justify-self-start"><SegmentedControl label="Pull requests" items={PRS.map((p) => ({ ...p, disabled: busy, title: 'Applies from the next group not started' }))} value={String(g.prs)} onchange={view.setPrs} /></span>
									{:else}
										<span>{PRS.find((p) => p.id === String(g.prs))?.label}</span>
									{/if}
								</div>
							{/if}
							<!-- eslint-disable-next-line svelte/no-navigation-without-resolve -- goalLink() resolves the route -->
							{#if g.continuesId}<div class={propRow}><span class={propLabel}>Continues</span><a class="hover:underline" href={goalLink(g.continuesId)}>← Continues an earlier goal</a></div>{/if}
							<!-- eslint-disable-next-line svelte/no-navigation-without-resolve -- goalLink() resolves the route -->
							{#if g.continuedById}<div class={propRow}><span class={propLabel}>Continued</span><a class="hover:underline" href={goalLink(g.continuedById)}>Continued by a new goal →</a></div>{/if}
						</div>
					</PanelSection>
					{#if got.covers.length}
						<PanelSection title="Also closes on merge" id="goal.covers" count={got.covers.length}>
							<ul class="m-0 flex list-none flex-col gap-1 pl-0 text-[13px]" data-testid="covers">
								{#each got.covers as c (c.id)}
									<li><a class="hover:underline" href="{resolve('/local/issue')}?id={c.id}" title={c.state}>{c.title}</a></li>
								{/each}
							</ul>
						</PanelSection>
					{/if}
					{#if got.stats?.timeline.length}
						<section aria-label="Stats" class="-mx-6 -my-2"><Stats stats={got.stats} tones={statTones} words={statWords} /></section>
					{/if}
					{#if got.heldUp}<HeldUp id="goal.held-up" heldUp={got.heldUp} />{/if}
					{#if got.setupStats?.timeline.length}
						<PanelSection title="Setup" id="goal.setup">
							<div class="flex flex-col gap-1" data-testid="setup-stages">
								<Stats compact stats={got.setupStats} tones={STAGE_TONES} words={STAGE_WORDS} />
								{#each deciders(got, 0, ['interview', 'facts', 'plan']) as line (line)}<p class="m-0 {caption}">{line}</p>{/each}
							</div>
						</PanelSection>
					{/if}
					{#if canEnd}
						<div class="flex flex-col gap-2">
							<button type="button" class="{btn('ghost')} self-start" aria-pressed={ending} onclick={view.toggleEnding}>End goal here…</button>
							{#if ending}
								<form
									class="flex flex-col gap-2"
									aria-label="End goal"
									onsubmit={press(() => view.end())}
								>
									{#if merged.length || openPrs.length}
										<div class="flex flex-col gap-1 text-[13px]" data-testid="end-keeps">
											{#if merged.length}
												<p class="m-0">Merged already, and staying on the default branch:</p>
												<ul class="m-0 list-disc pl-5">{#each merged as x (x.n)}<li>Group {x.n}: {x.title}</li>{/each}</ul>
											{/if}
											{#if openPrs.length}
												<p class="m-0">Still open, and staying open for you to merge or close:
													{#each openPrs as url, i (url)}{i ? ', ' : ''}<!-- eslint-disable-next-line svelte/no-navigation-without-resolve -- the goal's PR on Forgejo -->
													<a class="text-[var(--ds-brand)] underline" href={localPr(url) ? prHref(url, resolve('/local/pr')) : url} target={localPr(url) ? undefined : '_blank'} rel="noreferrer">{localPr(url) ? 'Local PR' : 'PR'} {prLabel(url)}</a>{/each}</p>
											{/if}
										</div>
									{/if}
									<Editor bind:value={view.reason} label="Why it ends here" placeholder="Why the goal ends here. Markdown." height={90} />
									<button type="submit" class="{btn()} self-start" disabled={busy || !view.reason.trim()}>End goal here</button>
								</form>
							{/if}
						</div>
					{/if}
				</aside>

				<div class="min-w-0 px-6 py-8 @3xl:col-start-1 @3xl:row-start-2 @3xl:px-10 @3xl:pt-0">
					<div class="mx-auto flex max-w-[1200px] flex-col gap-9">
						<!-- Progress: the groups as a list and the picked one beside it; Decisions: the record, a kind at a time. -->
						<section class="flex flex-col gap-4">
							<PRTabs label="Goal sections" bind:value={tab} items={[{ id: 'progress', label: 'Progress', count: got.groups.length }, { id: 'decisions', label: 'Decisions', count: got.stages.length + got.corrections.length }]} />
							{#if tab === 'progress'}
								{#if got.groups.length}
									<div class="@container">
										<div class="grid gap-4 @2xl:grid-cols-[210px_minmax(0,1fr)] @4xl:grid-cols-[280px_minmax(0,1fr)]">
											<!-- Narrow, the list is a row of numbered chips above the group. -->
											<ol class="m-0 flex list-none flex-wrap gap-1 pl-0 @2xl:flex-col @2xl:flex-nowrap" aria-label="Groups">
												{#each got.groups as x (x.n)}
													{@const done = x.steps.filter((st) => st.doneMs).length}
													<li>
														<button
															type="button"
															data-testid="group-row"
															aria-current={x.n === pickedN}
															aria-label="Group {x.n}: {x.title}"
															class="flex w-full items-start gap-2 rounded-[var(--ds-radius)] border border-transparent px-2.5 py-2 text-left hover:bg-accent aria-[current=true]:border-border aria-[current=true]:bg-secondary"
															onclick={() => ((view.chosen = x.n), (more = false))}
														>
															<span class="mt-[7px] size-2 flex-none rounded-full bg-current {toneText(GROUP[x.state])}" aria-hidden="true"></span>
															<span class="font-mono text-[12px] leading-[22px] text-muted-foreground">{String(x.n).padStart(2, '0')}</span>
															<span class="hidden min-w-0 flex-1 flex-col gap-1 @2xl:flex">
																<span class="line-clamp-2 text-[13px] leading-[1.4]">{x.title}</span>
																<span class="flex items-center gap-2 text-[12px] text-muted-foreground">
																	{x.state.replaceAll('_', ' ')} · {done} of {x.steps.length}
																	<span class="h-1 min-w-6 flex-1 overflow-hidden rounded-full bg-muted"><span class="block h-full bg-[var(--ds-success)]" style:width="{x.steps.length ? (100 * done) / x.steps.length : 0}%"></span></span>
																</span>
															</span>
														</button>
													</li>
												{/each}
											</ol>
											{#if picked}
												{@const x = picked}
												<div class="flex min-w-0 flex-col gap-4 rounded-lg border border-border bg-card px-5 py-4" data-testid="group">
													<div class="flex flex-wrap items-center gap-x-3 gap-y-2">
														<h3 class="m-0 min-w-0 flex-1 basis-52 text-[16px] font-semibold leading-snug"><span class="font-mono text-[13px] font-normal text-muted-foreground">{String(x.n).padStart(2, '0')}</span> {x.title}</h3>
														<span class={pill(GROUP[x.state])}>{x.state.replaceAll('_', ' ')}</span>
														<!-- eslint-disable-next-line svelte/no-navigation-without-resolve -- the group's PR on Forgejo -->
														{#if x.prUrl && localPr(x.prUrl)}<a class="{tag} hover:bg-accent" href={prHref(x.prUrl, resolve('/local/pr'))}>Local PR {prLabel(x.prUrl)}</a>{:else if x.prUrl}<a class="{tag} hover:bg-accent" href={x.prUrl} target="_blank" rel="noreferrer">PR ↗</a>{/if}
														<span class="flex flex-none items-center gap-2" data-testid="group-action">
															{#if x.state === 'running' && x.sessionId}
																<button type="button" class={btn('primary')} onclick={() => openSession(x.sessionId)}>Open session</button>
															{/if}
															<!-- Any group not done yet: its work landed elsewhere, or it isn't needed. A closed group on an open PR
															     is done by that PR's merge, so it has nothing to click. -->
															{#if canBeDone(x)}
																<button type="button" class={btn('ghost')} disabled={busy} onclick={press(() => view.groupDone(x.n))}>Group done</button>
															{/if}
														</span>
													</div>
												{#if x.stallSinceMs}
													<p class="m-0 text-[13px]" data-testid="goal-stall" role="status">{stallLabel(x.stallReview, x.stallSinceMs)}</p>
												{/if}
												{#if x.stats?.timeline.length}
													<div class="flex flex-col gap-1" data-testid="group-stages">
														<Stats compact stats={x.stats} tones={STAGE_TONES} words={STAGE_WORDS} />
														{#if counts(x.counts).length}<p class="m-0 {caption}" data-testid="stage-counts">{counts(x.counts).join(' · ')}</p>{/if}
														{#each deciders(got, x.n, ['draft', 'verify']) as line (line)}<p class="m-0 {caption}">{line}</p>{/each}
													</div>
												{/if}
												{#if x.largePr}<p class="m-0 text-[13px] text-[var(--ds-warning)]" data-testid="group-large-pr">{x.largePr}</p>{/if}
												{#if x.state === 'closed'}
													{#if x.look}<p class="m-0 text-[13px] text-[var(--ds-warning)]" data-testid="group-look">Before its PR merges, the goal's session looks at: {x.look}.</p>{/if}
													{@const w = view.closedWords(x)}
													<p class="m-0 {w.warn ? 'text-[13px] text-[var(--ds-warning)]' : caption}" data-testid={w.id}>{w.text}</p>
												{:else if x.state === 'not_started' && x.locked}
													<p class="m-0 {caption}">{x.locked}</p>
												{/if}
												{#if x.summary}
													<div class="flex flex-col items-start gap-1">
														<p class="m-0 text-[14px] leading-[1.55] whitespace-pre-line text-muted-foreground {more ? '' : 'line-clamp-3'}">{x.summary}</p>
														{#if x.summary.length > 240}<button type="button" class="text-[13px] text-muted-foreground underline hover:text-foreground" onclick={() => (more = !more)}>{more ? 'Less' : 'More'}</button>{/if}
													</div>
												{/if}
												<GroupSteps goalId={id} steps={x.steps} running={x.state === 'running'} verifying={x.verifying} ontick={view.ticked} />
												{#each approvedDraft(got, x.n) as approved (approved.n)}
													<details class="rounded-[var(--ds-radius)] border border-border" data-testid="approved-draft">
														<summary class="cursor-pointer px-3 py-1.5 text-[13px]">{approved.recorded ? 'Group plan' : 'Approved plan'}</summary>
														<Copyable text={approved.markdown}>
															<div {@attach fences} class="anvil-markdown border-t border-border px-3 py-2.5">
																<!-- eslint-disable-next-line svelte/no-at-html-tags -- rendered and sanitized on the server (anvil_core::markdown) -->
																{@html approved.html}
															</div>
														</Copyable>
													</details>
												{/each}
												{#if x.finishing || x.reviewActive}
													<div class="flex flex-wrap items-center gap-2" data-testid="finish-status">
														{#if x.finishing}
															<p class="m-0 text-[13px]" role="status">{finishingText(x.finishing, waitsFor)}</p>
														{:else if waitsFor}
															<p class="m-0 text-[13px]" role="status">Waiting: {waitsFor}</p>
														{:else}
															<p class="m-0 text-[13px]" role="status">review running in the background…</p>
														{/if}
														<button type="button" class={btn()} disabled={busy} onclick={press(view.stopFinish)}>Stop</button>
													</div>
												{:else if x.finished && x.state === 'running'}
													<p class="m-0 text-[13px]" data-testid="finished">finish_group passed, but its close refused (the session says why): fix it, then Close.</p>
												{/if}
												{#if x.notes}<p class="m-0 text-[13px]">Notes: {x.notes}</p>{/if}
												{#if x.patchPath}<p class="m-0 {caption}">Unsaved work saved as {x.patchPath}</p>{/if}
												{#each got.deviations.filter((d) => d.groupN === x.n) as d (d.createdMs)}
													<p class="m-0 text-[13px]">Deviation: {d.text}</p>
												{/each}
												{#if got.history.some((h) => h.groupN === x.n)}
													<ul class="m-0 list-none pl-0 text-[13px]" data-testid="group-history" aria-label="Group {x.n}'s PR history">
														{#each got.history.filter((h) => h.groupN === x.n) as h, i (i)}
															<li><span class="text-muted-foreground">{new Date(Number(h.atMs)).toLocaleString()}</span> {h.text}</li>
														{/each}
													</ul>
												{/if}
												</div>
											{/if}
										</div>
									</div>
								{/if}
							{:else}
								<!-- Prose, so its lines stay short enough to read. -->
								<div class="flex max-w-[900px] flex-col gap-4">
									<div class="overflow-x-auto"><SegmentedControl label="Decision kinds" items={kindItems} value={shownKind} onchange={(k: string) => (view.kind = k)} /></div>
									{#if shownKind === 'corrections'}
										<section aria-label="Corrections" class="flex flex-col gap-3">
											{#if !adding}<button type="button" class="{btn('ghost')} self-start" onclick={() => (view.adding = true)}>+ Correction</button>{/if}
							{#each got.corrections as c (c.createdMs)}
												<Copyable text={c.text}>
													<div data-testid="correction" class="flex flex-col gap-1.5 rounded-lg border border-border bg-card px-4 py-3 text-[13px]">
														<span class="text-muted-foreground">{new Date(Number(c.createdMs)).toLocaleDateString()}</span>
														<div {@attach fences} class="anvil-markdown">
															<!-- eslint-disable-next-line svelte/no-at-html-tags -- rendered and sanitized on the server (anvil_core::markdown) -->
															{@html c.html}
														</div>
														{#if c.replaces}<span class="text-muted-foreground">(replaces “{c.replaces}”)</span>{/if}
														{#if c.accepted}
															<span class="text-muted-foreground">Accepted: review sessions check this wording.</span>
														{:else if c.issueId && c.replaces}
															<button type="button" class="{btn('ghost')} self-start" disabled={busy} onclick={press(() => view.acceptCorrection(c.issueId))}>Accept</button>
														{/if}
													</div>
												</Copyable>
											{/each}
											{#if adding}
												<form
													class="flex flex-col gap-2"
													onsubmit={press(() => view.addCorrection())}
												>
													<Editor bind:value={view.correction} label="Correction" placeholder="What the plan gets wrong, and what is right instead. Markdown." />
													<div class="flex flex-col gap-1">
														<span class={fieldLabel}>The plan's wording it replaces (optional)</span>
														<Editor bind:value={view.replaces} label="The plan's wording it replaces" height={70} autofocus={false} />
													</div>
													<div class="flex gap-2">
														<button type="submit" class={btn('primary')} disabled={busy || !view.correction.trim()}>Add correction</button>
														<button type="button" class={btn('ghost')} onclick={view.dropCorrection}>Cancel</button>
													</div>
												</form>
											{/if}
										</section>
									{:else if shownStage}
										{@const s = shownStage}
										{@const by = view.proposedBy(s.json)}
										{@const list = listOf(s.stage, s.json)}
										<div class="flex flex-col gap-3" data-testid="stage">
											<div class="flex flex-wrap items-center gap-2">
												<span class="text-[14px] font-medium">{KINDS[s.stage] ?? s.stage}</span>
												<span class={tag}>{decision(s.stage, s.json)}</span>
												{#if by}<span class={caption} data-testid="stage-by">by <button type="button" class="underline" onclick={() => openSession(by.id)}>{sessionName(by)}</button></span>{/if}
												<span class="flex-1"></span>
												{#if versions.length > 1}
													<!-- The other versions: plan 1 (denied) before plan 2, a checkpoint per group. -->
													<SegmentedControl
														label="Versions"
														items={versions.map((v, k) => ({ id: String(k), label: versionLabel(v.stage, v.n, v.json) }))}
														value={String(versions.indexOf(s))}
														onchange={(k: string) => (view.version = { ...view.version, [shownKind]: Number(k) })}
													/>
												{/if}
											</div>
											<Copyable text={s.markdown}>
												{#if list.facts.length}
													<ol class="m-0 flex list-none flex-col gap-2 pl-0" aria-label="Facts">
														{#each list.facts as f (f.id)}
															<li class="flex gap-3 rounded-lg border border-border bg-card px-4 py-3" data-testid="fact-card">
																<span class="w-5 flex-none text-right font-mono text-[12px] leading-[22px] text-muted-foreground">{f.id}</span>
																<div class="flex min-w-0 flex-1 flex-col gap-1.5">
																	<p class="m-0 text-[14px] leading-[1.55]">{f.text}</p>
																	{#if f.test}<p class="m-0 font-mono text-[12px] text-muted-foreground [overflow-wrap:anywhere]">{f.test}</p>{/if}
																</div>
															</li>
														{/each}
													</ol>
													{#if list.feedback}<p class="mt-3 mb-0 text-[14px] leading-[1.55] whitespace-pre-wrap [overflow-wrap:anywhere]" data-testid="facts-feedback">{list.feedback}</p>{/if}
												{:else if list.challenges.length}
													<Challenges challenges={list.challenges} />
												{:else if list.groups.length}
													<ol class="m-0 flex list-none flex-col gap-2 pl-0" aria-label="Groups">
														{#each list.groups as x (x.n)}
															<li class="flex flex-wrap items-baseline gap-x-3 gap-y-1 rounded-lg border border-border bg-card px-4 py-3" data-testid="group-card">
																<span class="w-5 flex-none text-right font-mono text-[12px] text-muted-foreground">{x.n}</span>
																<span class="min-w-0 flex-1 basis-60 text-[14px] font-medium">{x.title}</span>
																<span class={caption}>{x.steps.length} {x.steps.length === 1 ? 'step' : 'steps'}{x.facts.length ? ` · ${x.facts.length === 1 ? 'fact' : 'facts'} ${x.facts.join(', ')}` : ''}</span>
															</li>
														{/each}
													</ol>
												{:else}
													<div {@attach fences} class="anvil-markdown rounded-lg border border-border bg-card px-5 py-4">
														<!-- eslint-disable-next-line svelte/no-at-html-tags -- rendered and sanitized on the server (anvil_core::markdown) -->
														{@html s.html}
													</div>
												{/if}
											</Copyable>
										</div>
									{/if}
								</div>
							{/if}
						</section>
					</div>
				</div>
			</div>
		{:else if id && !unread}
			<p class="px-10 pt-4 text-muted-foreground" role="status">Loading goal…</p>
		{/if}
	</div>
</div>
{:else if mode.known}
	<EmptyState
		title={mode.current === Mode.PAIR ? 'Goals are hidden in Pair mode.' : 'Goals are hidden in Quiet mode.'}
		text="They are kept, and show again in Assistant mode."
	/>
{/if}
