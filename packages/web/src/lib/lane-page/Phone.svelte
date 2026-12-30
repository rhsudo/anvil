<!--
	A lane's page on a phone: its state, done of total and its age stay at the top, over the desktop's four sections. What
	is picked from a list (the agent, a lane to move to, an issue to add) is picked in a sheet. Its behaviour is
	state.svelte.ts's.
-->
<script lang="ts">
	import { resolve } from '$app/paths';
	import { Icon, PhoneRow, PhoneSections, PhoneSelect, PhoneSheet, press, ProgressBar, phone, toneText } from '@anvil/design-system';
	import { goalWords, matches, runningGoals } from '#lib/board.ts';
	import { short } from '#lib/duration.ts';
	import { STAGE_TONES, STAGE_WORDS } from '#lib/goalStages.ts';
	import { assistant } from '#lib/mode.svelte.ts';
	import { ciHref, prLabel } from '#lib/prLinks.ts';
	import TopBar from '#lib/shell/TopBar.svelte';
	import Stats from '#lib/Stats.svelte';
	import { folderName } from '#lib/terminals.svelte.ts';
	import Title from '#lib/Title.svelte';
	import type { Issue } from '../../client/anvil/v1/issue_pb.ts';
	import { day, utcDay } from './burnup.ts';
	import PhoneBurnup from './PhoneBurnup.svelte';
	import { TONES, WORDS, eventWho, markText, personWho, type LanePage } from './state.svelte.ts';

	let { view }: { view: LanePage } = $props();

	const got = $derived(view.got);
	const lane = $derived(view.lane);
	/** The issue whose lane is being picked. */
	let moving = $state<Issue>();
	let adding = $state(false);
	let find = $state('');
	const unlaned = $derived((got?.unlaned ?? []).filter((i) => matches([i.title, i.key, i.type], find)));
	const sections = $derived(view.tabs.map((t) => ({ ...t, href: `${resolve('/lane')}?id=${encodeURIComponent(view.id)}&tab=${t.id}` })));
	const sheetOpen = $derived(view.choosing || !!moving || adding);

	type PhoneTone = Parameters<typeof phone.tag>[0];
	const STATE_TAGS: Record<string, PhoneTone> = { active: 'info', done: 'ok' };
	const ISSUE_TAGS: Record<string, PhoneTone> = { in_progress: 'info', closed: 'ok' };
	const MARK_TAGS: Record<string, PhoneTone> = { covered: 'ok', added_after: 'warn' };
	const link = 'inline-flex min-h-11 min-w-11 items-center text-[14px] text-muted-foreground underline [overflow-wrap:anywhere]';
	const quiet = 'text-[14px] text-muted-foreground';
	const alert = 'px-4 py-2 font-sans text-[14px] text-[var(--ds-danger)] [overflow-wrap:anywhere]';

	async function moveTo(laneId: bigint) {
		if (moving && (await view.move(moving, laneId))) moving = undefined;
	}
	async function add(id: string) {
		if (await view.add(id)) adding = false;
	}
</script>

<!-- A sheet covers the page, so what Anvil refused shows in it. -->
{#snippet refused()}
	{#if view.error}<p role="alert" class={alert}>{view.error}</p>{/if}
{/snippet}

<Title page={lane?.name ?? 'Lane'} />
<TopBar sub={got && folderName(got.path)}>
	<a class={phone.iconBtn} href={resolve('/issues')} aria-label="Board"><Icon name="target" size={22} /></a>
</TopBar>

<div class="flex h-full min-h-0 flex-col font-sans text-[15px] leading-[1.5]">
	{#if !sheetOpen}{@render refused()}{/if}
	{#if got && lane}
		<header class="grid flex-none gap-2 border-b border-border px-4 py-3">
			<div class="flex flex-wrap items-center gap-x-3 gap-y-1 text-[13px] text-muted-foreground">
				<span class={phone.tag(STATE_TAGS[got.state])} data-testid="lane-state">{got.state}</span>
				<span class="font-[550] text-foreground" data-testid="lane-progress">{lane.done} of {lane.total}</span>
				<span data-testid="lane-started">{got.startedMs ? `Started ${day(got.startedMs)}` : 'Not started'}</span>
				<span data-testid="lane-age">{short(Number(lane.ageMs))} old</span>
				{#if lane.leadMs > 0n}<span data-testid="lane-lead">lead {short(Number(lane.leadMs))}</span>{/if}
			</div>
			<ProgressBar value={lane.total ? (100 * lane.done) / lane.total : 0} label="{lane.done} of {lane.total} done" />
		</header>
		<!-- A change of section keeps the focus (SvelteKit's `reset`, read from ancestors). -->
		<div class="flex-none" data-sveltekit-reset="false"><PhoneSections label="Lane sections" sections={sections} current={view.tab} /></div>
		<!-- Each section opens at its top. -->
		{#key view.tab}
			<div class="min-h-0 flex-1 overflow-y-auto pb-6" data-testid="lane-section">
				{#if view.tab === 'overview'}
					{#if view.goalDraft !== undefined}
						<form
							class="grid gap-3 px-4 py-4"
							onsubmit={press(() => view.saveGoal())}
						>
							<textarea class="{phone.textarea} min-h-60" aria-label="Lane goal (markdown)" bind:value={view.goalDraft}></textarea>
							<div class={phone.btns}>
								<button type="button" class={phone.btn()} onclick={() => (view.goalDraft = undefined)}>Cancel</button>
								<button type="submit" class={phone.btn('primary')}>Save</button>
							</div>
						</form>
					{:else}
						<div class="grid gap-3 px-4 py-4">
							<div class="anvil-markdown min-w-0 [overflow-wrap:anywhere]" data-testid="lane-goal">
								{#if lane.goal}
									<!-- eslint-disable-next-line svelte/no-at-html-tags -- rendered and sanitized on the server (anvil_core::markdown) -->
									{@html got.goalHtml}
								{:else}
									<p class="text-muted-foreground">No goal statement yet.</p>
								{/if}
							</div>
							<button type="button" class="{phone.btn('default', true)} justify-self-start" onclick={() => (view.goalDraft = lane.goal)}>Edit</button>
						</div>
					{/if}
					{#if (view.canSetUp && assistant()) || view.canQueue}
						<div class="{phone.btns} px-4 pb-4">
							{#if view.canSetUp && assistant()}<button type="button" class={phone.btn('primary')} onclick={view.choose}>Set up goal</button>{/if}
							{#if view.canQueue}<button type="button" class={phone.btn('primary')} disabled={view.busy} onclick={press(view.addToQueue)}>Add to queue</button>{/if}
						</div>
					{/if}
					<!-- Quiet mode hides the lane's goal (kept, and back in Assistant mode). -->
					{#if view.laneGoal?.goal?.goal && assistant()}
						{@const g = view.laneGoal.goal}
						{@const running = g.groups.find((x) => x.state === 'running')}
						<section class="border-t border-border" aria-label="The lane's goal" data-testid="lane-goal-panel">
							<div class="px-4 pt-3">
								<a class="flex min-h-11 items-center font-[550] underline [overflow-wrap:anywhere]" href="{resolve('/local/goal')}?id={encodeURIComponent(g.goal!.id)}">{g.goal!.title}</a>
								<p class="flex flex-wrap items-center gap-2 {quiet}">
									<span class={phone.tag('info')}>{goalWords(g.goal!.state)}</span>
									{#if running}<span data-testid="lane-goal-running">Group {running.n} running</span>{/if}
								</p>
							</div>
							<ol>
								{#each g.groups as x (x.n)}
									<li class="border-b border-border px-4 py-3" data-testid="lane-goal-group">
										<p class="[overflow-wrap:anywhere]"><span class="font-mono text-muted-foreground">{x.n}</span> {x.title}</p>
										<p class={quiet}>{x.state.replaceAll('_', ' ')}</p>
										{#if x.stats}<Stats compact stats={x.stats} tones={STAGE_TONES} words={STAGE_WORDS} />{/if}
										{#if x.prUrl}
											<div class="flex flex-wrap gap-x-4">
												<!-- eslint-disable-next-line svelte/no-navigation-without-resolve -- goalPrHref resolves the route -->
												<a class={link} href={view.groupPr(x.prUrl)} data-testid="lane-goal-pr">PR {prLabel(x.prUrl)}</a>
												<!-- eslint-disable-next-line svelte/no-navigation-without-resolve -- goalPrHref resolves the route -->
												<a class={link} href={ciHref(view.groupPr(x.prUrl))} data-testid="lane-goal-ci">CI</a>
											</div>
										{/if}
									</li>
								{/each}
							</ol>
						</section>
					{/if}
				{:else if view.tab === 'issues'}
					<ul>
						{#each got.issues as li (li.issue?.id)}
							{@const i = li.issue!}
							{@const m = view.marks[i.id]}
							<li class="border-b border-border py-1.5 pl-4 pr-1.5" data-testid="lane-issue">
								<div class="flex items-start gap-1">
									<a class="flex min-h-11 min-w-0 flex-1 items-center font-[550] leading-[1.35] [overflow-wrap:anywhere]" href="{resolve('/local/issue')}?id={encodeURIComponent(i.id)}">{i.title}</a>
									<button
										type="button"
										class={phone.iconBtn}
										aria-haspopup="dialog"
										aria-label="Move {i.title}"
										onclick={() => {
											view.error = '';
											moving = i;
										}}><Icon name="more" size={22} /></button
									>
								</div>
								<div class="flex flex-wrap items-center gap-2 pb-1.5">
									<span class={phone.tag(ISSUE_TAGS[i.state])}>{i.state.replaceAll('_', ' ')}</span>
									{#if m}<span class={phone.tag(MARK_TAGS[m.mark])} data-testid="lane-mark">{markText(m)}</span>{/if}
								</div>
								{#each assistant() ? runningGoals(view.live, i.id) : [] as g (g.id)}
									<div><a class={link} href="{resolve('/local/goal')}?id={encodeURIComponent(g.id)}" data-testid="lane-goal-link">Goal: {g.title || g.issueTitle} ({goalWords(g.state)})</a></div>
								{/each}
								{#each li.links as l (l.url)}
									<div class="flex flex-wrap gap-x-4">
										<!-- eslint-disable-next-line svelte/no-navigation-without-resolve -- issuePrHref resolves the route -->
										<a class={link} href={view.prHref(l)} data-testid="lane-pr">PR {l.repo} {prLabel(l.url)}</a>
										<!-- eslint-disable-next-line svelte/no-navigation-without-resolve -- issuePrHref resolves the route -->
										<a class={link} href={ciHref(view.prHref(l))} data-testid="lane-ci">CI</a>
									</div>
								{/each}
							</li>
						{:else}
							<li class="px-4 py-3 {quiet}">No issue in this lane.</li>
						{/each}
					</ul>
					<div class="px-4 pt-4">
						<button
							type="button"
							class="{phone.btn()} w-full"
							onclick={() => {
								view.error = find = '';
								adding = true;
							}}>Add an issue</button
						>
					</div>
				{:else if view.tab === 'progress' && got.progress}
					{@const p = got.progress}
					<div class="grid min-w-0 grid-cols-[minmax(0,1fr)] gap-5 px-4 py-4">
						<p class="flex flex-wrap gap-x-5 gap-y-1">
							<span data-testid="lane-done"><b>{lane.done} of {lane.total}</b> done</span>
							<span data-testid="lane-pace">{p.perWeek > 0 ? `${p.perWeek.toFixed(1)} per week` : 'No pace yet'}</span>
							<!-- Said in words: a finger has no hover for the desktop's hint. -->
							<span data-testid="lane-finish">{p.finishMs ? `Finish ${utcDay(p.finishMs)} at this pace` : 'No finish expected yet'}</span>
						</p>
						<PhoneBurnup {view} />
						{#if p.states.length}
							<div class="grid gap-2" data-testid="lane-states">
								<div class="flex h-2 gap-0.5 overflow-hidden rounded-full" role="img" aria-label="Issues by state">
									{#each p.states as s (s.state)}<span class="{toneText(TONES[s.state] ?? 'muted')} min-w-1 bg-current" style:flex-grow={s.count}></span>{/each}
								</div>
								<p class="flex flex-wrap gap-x-4 gap-y-1 text-[13px] text-muted-foreground">
									{#each p.states as s (s.state)}<span>{s.count} {(WORDS[s.state] ?? s.state).toLowerCase()}</span>{/each}
									<span>{p.states.reduce((n, s) => n + s.count, 0)} in all</span>
								</p>
							</div>
						{/if}
						{#if p.time}
							<div>
								<h2 class={phone.heading}>Total time in each state</h2>
								<Stats stats={p.time} tones={TONES} words={WORDS} compact />
								{#if p.time.cycleMs > 0n}<p class="mt-2 text-[13px] text-muted-foreground" data-testid="lane-cycle">Cycle time {short(Number(p.time.cycleMs))} (mean)</p>{/if}
							</div>
						{/if}
						<div>
							<h2 class={phone.heading}>People</h2>
							<ul class="mt-2 grid gap-2">
								{#each p.people as person (person.actor + person.actorRef)}
									<li class="flex flex-wrap gap-x-3 text-[14px]" data-testid="lane-person">
										<span class="[overflow-wrap:anywhere]">{personWho(person)}</span>
										<span class="text-muted-foreground">{person.count} closed or decided</span>
										<span class="ml-auto font-mono">{Math.round(person.share * 100)}%</span>
									</li>
								{:else}
									<li class={quiet}>No issue closed or decided yet.</li>
								{/each}
							</ul>
						</div>
					</div>
				{:else}
					<ol>
						{#each got.events as e, n (n)}
							<li class="border-b border-border px-4 py-3 text-[14px]" data-testid="lane-event">
								<p class="[overflow-wrap:anywhere]">{eventWho(e)} <span class="font-mono text-[13px]">{e.event?.action}</span> <span class="text-muted-foreground">{e.issueId ? e.issueTitle : 'Lane'}</span></p>
								<p class="text-[13px] text-muted-foreground">{new Date(Number(e.event?.atMs ?? 0n)).toLocaleString()}</p>
							</li>
						{:else}
							<li class="px-4 py-3 {quiet}">Nothing yet.</li>
						{/each}
					</ol>
				{/if}
			</div>
		{/key}
	{:else if !view.error}
		<p class="px-4 py-3 {quiet}" role="status">Loading…</p>
	{/if}
</div>

<PhoneSheet title="Set up goal" flush bind:open={view.choosing}>
	<PhoneSelect label="Agent" bind:value={view.starter.choice} options={view.starter.choices} disabled={view.busy} />
	{@render refused()}
	<div class="px-4 pt-4"><button type="button" class="{phone.btn('primary')} w-full" disabled={view.busy} onclick={press(view.setUpGoal)}>Start</button></div>
</PhoneSheet>

<PhoneSheet title="Move to" flush bind:open={() => !!moving, (open: boolean) => void (open || (moving = undefined))}>
	{#if moving}
		<p class="px-4 pb-2 {quiet} [overflow-wrap:anywhere]">{moving.title}</p>
		{@render refused()}
		{#each view.others as o (o.id)}<PhoneRow one title={o.name} disabled={view.busy} onclick={press(() => moveTo(o.id))} />{/each}
		<PhoneRow one title="No lane" disabled={view.busy} onclick={press(() => moveTo(0n))} />
	{/if}
</PhoneSheet>

<PhoneSheet title="Add an issue" flush bind:open={adding}>
	{#if adding}
		{@render refused()}
		{#if got?.unlaned.length}
			<div class="px-4 pb-2">
				<label class={phone.search}><Icon name="search" size={18} /><input type="search" class={phone.searchInput} aria-label="Search issues in no lane" bind:value={find} /></label>
			</div>
		{/if}
		{#each unlaned as i (i.id)}<PhoneRow title={i.title} sub={[i.key, i.type].filter(Boolean).join(' · ')} disabled={view.busy} onclick={press(() => add(i.id))} />{:else}<p class="px-4 py-3 {quiet}">{find.trim() ? `No issue matches “${find}”.` : 'No open issue is without a lane.'}</p>{/each}
	{/if}
</PhoneSheet>
