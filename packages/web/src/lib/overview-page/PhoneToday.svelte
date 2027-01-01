<script lang="ts">
	// The Overview's Today on a phone: the counts, the briefing, what waits for the reader, what runs now and next,
	// priorities, milestones, the pull request lanes, the sessions and the starred repositories.
	import { resolve } from '$app/paths';
	import { PhoneRow, ProgressBar, phone, toneText, type LaneData, press } from '@anvil/design-system';
	import { runsOnLabel } from '#lib/agents.ts';
	import { NO_MILESTONE, dueDate, overdue } from '#lib/board.ts';
	import { assistant } from '#lib/mode.svelte.ts';
	import { forecastWords, issueStateTone, nowCard, prCiWord } from '#lib/overview.ts';
	import { folderName, sessionName, sessionPlace, showInDock } from '#lib/terminals.svelte.ts';
	import { DashboardPriority } from '../../client/anvil/v1/overview_pb.ts';
	import PhoneBriefing from './PhoneBriefing.svelte';
	import PhonePull from './PhonePull.svelte';
	import type { OverviewPage, Row } from './state.svelte.ts';
	import { counts, goalHref, issueHref } from './words.ts';

	let { page }: { page: OverviewPage } = $props();
	const d = $derived(page.d);

	const PRIORITIES = 5;
	let all = $state(false);
	const priorities = $derived(d?.priorities ?? []);
	/** A lane shows its first rows; the queue holds the rest. */
	const LANE = 5;
	const quiet = 'px-4 py-2 font-sans text-[14px] text-muted-foreground';
	const small = 'text-[13px] leading-[1.4] text-muted-foreground [overflow-wrap:anywhere]';
	const fold = 'flex min-h-[52px] w-full touch-manipulation items-center border-b border-border px-4 text-left font-sans text-[15px] text-muted-foreground';
</script>

{#snippet caption(title: string, count?: number)}
	<div class={phone.caption}><h2 class={phone.heading}>{title}{count === undefined ? '' : ` (${count})`}</h2></div>
{/snippet}

{#snippet lane(l: LaneData<Row>, waiting = false)}
	{@const open = !waiting || page.waitingOpen}
	<section aria-label={l.label} data-testid="lane" data-lane={l.id}>
		<div class="flex min-h-11 items-center gap-2 border-b border-border bg-muted/30 pr-1.5 pl-4 font-sans text-[14px]">
			<h3 class="min-w-0 flex-1 font-[550]">
				{#if waiting && l.rows.length}<button type="button" class="min-h-11 w-full touch-manipulation text-left" aria-expanded={open} onclick={() => page.setWaiting(!open)}>{open ? '▾' : '▸'} {l.label}</button>{:else}{l.label}{/if}
			</h3>
			{#if l.rows.length}
				<button type="button" class="{phone.iconBtn} font-mono text-[14px]" aria-label="{l.label}: open all {l.rows.length} in the queue" onclick={press(() => page.showLane(l.id))}>{l.rows.length}</button>
			{:else}<span class="pr-2.5 text-[13px] text-muted-foreground">{l.empty}</span>{/if}
		</div>
		{#if l.rows.length && l.summary}<p class={quiet}>{l.summary}</p>{/if}
		{#if open}
			<ul>{#each l.rows.slice(0, LANE) as row (row.key)}<PhonePull {page} {row} />{/each}</ul>
			{#if l.rows.length > LANE}<button type="button" class={fold} onclick={press(() => page.showLane(l.id))}>Show all {l.rows.length}</button>{/if}
			{#if l.parked?.length}
				<details>
					<summary class={fold}>Parked ({l.parked.length})</summary>
					<ul>{#each l.parked as row (row.key)}<PhonePull {page} {row} />{/each}</ul>
				</details>
			{/if}
		{/if}
	</section>
{/snippet}

<nav aria-label="Counts" class="grid grid-cols-2 gap-2 px-4 pt-3">
	{#each counts(d) as t (t.label)}
		<!-- eslint-disable-next-line svelte/no-navigation-without-resolve -- counts() resolves each -->
		<a href={t.href} class="{phone.card()} flex min-h-12 min-w-0 flex-col justify-center px-3 py-2" data-testid="count">
			<span class="flex items-baseline justify-between gap-2"><span class="text-[13px] text-muted-foreground">{t.label}</span><b class="flex-none text-[17px] font-[650] tabular-nums">{t.value}</b></span>
			{#if t.detail}<span class="text-[12px] leading-[1.35] text-muted-foreground [overflow-wrap:anywhere]">{t.detail}</span>{/if}
		</a>
	{/each}
</nav>

{#if assistant()}<PhoneBriefing briefing={page.briefing} />{/if}

<section aria-label="Needs you">
	{@render caption('Needs you', page.needs.length + page.issueProposals.length)}
	<ul class="border-t border-border">
		{#each page.issueProposals as p (p.sessionId)}<li><PhoneRow title={p.title} sub="issue proposal" onclick={() => showInDock(p.sessionId)} /></li>{/each}
		{#each page.needs as c (c.key)}<li><PhoneRow title={c.title} sub={c.needs} href={page.cardLink(c)} /></li>{/each}
		{#if !page.needs.length && !page.issueProposals.length}<li class={quiet}>{page.needsLoaded ? 'Nothing waits on you.' : 'Loading…'}</li>{/if}
	</ul>
</section>

<section aria-label="Now">
	{@render caption('Now', d?.now.length ?? 0)}
	<ul class="border-t border-border">
		{#each d?.now ?? [] as g (g.goalId)}
			{@const c = nowCard(g, page.nowMs)}
			{@const ci = prCiWord(g.prCi)}
			<li class="border-b border-border" data-testid="now-card">
				<div class="[&>a]:border-b-0"><PhoneRow title={g.title} sub="{folderName(g.repo)} · {c.group}{g.oneShot ? ' · one-shot' : ''}" href={goalHref(g.goalId)} /></div>
				<div class="flex flex-col gap-2 px-4 pb-3 font-sans">
					<span class="flex"><ProgressBar value={c.progress} label="{g.stepsDone} of {g.stepsTotal} steps" /></span>
					<p class={small}>
						{g.stepsDone} of {g.stepsTotal} steps{#if g.waits}<span class={toneText('warn')}> · Waits: {g.waits}</span>{/if}{#if ci}<span class={toneText(ci === 'CI failed' ? 'danger' : 'ok')}> · {ci}</span>{/if}
					</p>
					{#if g.sessionId}<button type="button" class="{phone.btn('default', true)} self-start" onclick={() => showInDock(g.sessionId)}>Session{c.running ? `, ${c.running}` : ''}</button>{/if}
				</div>
			</li>
		{:else}<li class={quiet}>No goal is running.</li>{/each}
	</ul>
</section>

<section aria-label="Next">
	{@render caption('Next')}
	<div class="border-t border-border">
		{#each d?.next ?? [] as r (r.cwd)}
			<div data-testid="next-repo">
				<p class="flex justify-between gap-3 border-b border-border bg-muted/30 px-4 py-2 font-sans text-[14px]"><span class="min-w-0 truncate font-[550]">{r.name || folderName(r.cwd)}</span><span class="flex-none text-muted-foreground">{r.openPrs} of {r.prLimit} open PRs</span></p>
				<ol>
					{#each r.items as i (i.issueId || i.goalId)}<li><PhoneRow title={i.title} sub={runsOnLabel(i)} href={i.issueId ? issueHref(i.issueId) : undefined} /></li>{:else}<li class={quiet}>Nothing queued.</li>{/each}
				</ol>
			</div>
		{:else}<p class={quiet}>Nothing queued.</p>{/each}
	</div>
</section>

<section aria-label="Priorities">
	{@render caption('Priorities', priorities.length)}
	<ul class="border-t border-border">
		{#each all ? priorities : priorities.slice(0, PRIORITIES) as i (i.id)}
			{@const urgent = i.priority === DashboardPriority.URGENT}
			<li data-testid="priority">
				<PhoneRow title={i.title} sub={[i.key, issueStateTone(i.state).word].filter(Boolean).join(' · ')} href={issueHref(i.id)}>
					{#snippet right()}<span class={phone.tag(urgent ? 'danger' : 'warn')}>{urgent ? 'Urgent' : 'High'}</span>{/snippet}
				</PhoneRow>
			</li>
		{:else}<li class={quiet}>No urgent or high issue waits.</li>{/each}
	</ul>
	{#if priorities.length > PRIORITIES}<button type="button" class={fold} aria-expanded={all} onclick={() => (all = !all)}>{all ? 'Show fewer' : `Show all ${priorities.length}`}</button>{/if}
</section>

<section aria-label="Milestones">
	{@render caption('Milestones', d?.milestones.length ?? 0)}
	<ul class="border-t border-border">
		{#each d?.milestones ?? [] as m (m.id)}
			{@const forecast = forecastWords(m)}
			{@const late = m.done < m.total && overdue(m.due)}
			<li data-testid="milestone-row">
				<!-- eslint-disable-next-line svelte/no-navigation-without-resolve -- the route is resolved; only the fragment differs -->
				<a class={phone.row()} href="{resolve('/issues')}#milestone-{m.id}">
					<span class="{phone.rowText} flex flex-col gap-1.5">
						<span class={phone.rowTitle}>{m.name}</span>
						<span class="flex"><ProgressBar value={m.total ? (100 * m.done) / m.total : 0} label="{m.name}: {m.done} of {m.total} done" /></span>
						<span class={small}>{m.done} of {m.total} done · {m.inProgress} in progress · <span class={late ? toneText('danger') : ''}>{m.due ? `${late ? 'overdue, ' : 'due '}${dueDate(m.due)}` : 'no due day'}</span> · <span class={toneText(forecast.tone)}>{forecast.text}</span></span>
					</span>
				</a>
			</li>
		{:else}<li class={quiet}>No unfinished milestone. Issues makes them, on its Milestones tab.</li>{/each}
		<li class={quiet} data-testid="no-milestone-row">{NO_MILESTONE}: {d?.noMilestone ?? 0} open</li>
	</ul>
</section>

<section aria-label="Pull requests">
	{@render caption('Pull requests')}
	<div class="border-t border-border">
		{#if page.noForge}
			<PhoneRow title="Your pull requests on a Forgejo server show here with the Forgejo adapter" sub="Set it up in Settings." icon="info" href="{resolve('/settings')}?section=forgejo" />
		{:else if page.s && !page.s.login}
			<PhoneRow title="Sign in to Forgejo to see your PRs" sub="In Settings." icon="info" href="{resolve('/settings')}?section=forgejo" />
		{:else if page.synced}
			{#if page.summary}<p class={quiet}>{page.summary}</p>{/if}
			{#if page.allClear}<p role="status" class={quiet}>All clear. Nothing needs you right now.</p>{:else}{#each page.action as l (l.id)}{@render lane(l)}{/each}{/if}
			{#if page.waiting}{@render lane(page.waiting, true)}{/if}
			{#if page.footnote}<p class={quiet}>{page.footnote}</p>{/if}
		{:else}
			<!-- Before the first sync the lanes are empty, which is not the same as all clear. -->
			<p class={quiet}>{page.s?.sync?.message || 'Loading…'}</p>
		{/if}
	</div>
</section>

<section aria-label="Sessions running" id="sessions-running">
	{@render caption('Sessions running', page.live.length)}
	<ul class="border-t border-border">
		{#each page.live as t (t.id)}<li><PhoneRow title={sessionName(t)} sub={t.title ? sessionPlace(t) : undefined} dot="ok" onclick={() => showInDock(t.id)} /></li>{:else}<li class={quiet}>No session is running.</li>{/each}
	</ul>
</section>

<section aria-label="Starred repositories">
	{@render caption('Starred repositories', page.stars.length)}
	<ul class="border-t border-border">
		{#each page.stars as r (r.path)}
			{@const list = page.branches(r.path)}
			<li>
				<details>
					<summary class={phone.row()}>
						<span class={phone.rowText}><span class={phone.rowTitle}>{r.name || folderName(r.path)}</span><span class="{phone.rowSub} [overflow-wrap:anywhere]">{r.path} · {list.length} {list.length === 1 ? 'branch' : 'branches'}</span></span>
					</summary>
					<ul class="pl-4">{#each list as b (b.href)}<li><PhoneRow title={b.label} sub={b.hint} icon="branch" href={b.href} /></li>{/each}</ul>
				</details>
			</li>
		{:else}<li class={quiet}>Star a repository on Local to see it here.</li>{/each}
	</ul>
	{#if !page.stars.length}<PhoneRow one title="Open Local" icon="folder" href={resolve('/local')} />{/if}
</section>
