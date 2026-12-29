<!--
	A lane's page on a computer: its state, when work started, done of total, its age and lead time; then Overview (its goal
	statement and the lane's own goal), Issues, Activity and Progress. Its behaviour is state.svelte.ts's.
-->
<script lang="ts">
	import { resolve } from '$app/paths';
	import { Badge, Banner, btn, ProgressBar, PRTabs, SelectField, SplitButton, textarea, toneText, Toolbar } from '@anvil/design-system';
	import { goalWords, runningGoals } from '#lib/board.ts';
	import { short } from '#lib/duration.ts';
	import { STAGE_TONES, STAGE_WORDS } from '#lib/goalStages.ts';
	import { assistant } from '#lib/mode.svelte.ts';
	import PiModel from '#lib/PiModel.svelte';
	import { ciHref, prLabel } from '#lib/prLinks.ts';
	import Stats from '#lib/Stats.svelte';
	import Title from '#lib/Title.svelte';
	import { PAD, burnup, day, utcDay } from './burnup.ts';
	import { STATE, TONES, WORDS, eventWho, markText, personWho, type LanePage } from './state.svelte.ts';

	let { view }: { view: LanePage } = $props();

	const got = $derived(view.got);
	const lane = $derived(view.lane);
	const setUpItems = $derived([
		{ caption: 'CLI' },
		{ label: view.starter.label('claude'), hint: view.starter.cli === 'claude' ? '✓' : undefined, onselect: () => (view.starter.cli = 'claude') },
		{ label: 'pi', hint: view.starter.cli === 'pi' ? '✓' : undefined, onselect: () => (view.starter.cli = 'pi') }
	]);
	let adding = $state('');
	const W = 600,
		H = 180;
	const chart = $derived(burnup(got?.progress, Date.now(), W, H));
</script>

<Title page={lane?.name ?? 'Lane'} />

<!-- Five rows: the toolbar, the error, the header, the tabs, then the tab that scrolls. -->
<div class="grid h-full min-h-0 grid-cols-[minmax(0,1fr)] grid-rows-[auto_auto_auto_auto_minmax(0,1fr)]">
	<Toolbar title={lane?.name ?? 'Lane'} sub={got?.path ?? ''}>
		{#if view.canSetUp && assistant() && view.starter.cli === 'pi'}<PiModel bind:value={view.starter.piModel} disabled={view.starting} />{/if}
		{#if view.canSetUp && assistant()}<SplitButton label="Set up goal with {view.starter.label()}" items={setUpItems} disabled={view.starting} onclick={view.setUpGoal} />{/if}
		{#if view.canQueue}<button class={btn('ghost')} onclick={view.addToQueue}>Add to queue</button>{/if}
		<a class={btn('ghost')} href={resolve('/issues')}>Board</a>
	</Toolbar>
	<div>{#if view.error}<Banner tone="danger" icon="alert">{view.error}</Banner>{/if}</div>
	{#if got && lane}
		<header class="flex flex-wrap items-center gap-3 border-b border-border px-6 py-3 font-mono text-[12px] text-muted-foreground">
			<span data-testid="lane-state"><Badge tone={STATE[got.state] ?? 'draft'}>{got.state}</Badge></span>
			<span data-testid="lane-started">{got.startedMs ? `Started ${day(got.startedMs)}` : 'Not started'}</span>
			<span data-testid="lane-progress">{lane.done} of {lane.total}</span>
			<span class="w-32"><ProgressBar value={lane.total ? (100 * lane.done) / lane.total : 0} label="{lane.done} of {lane.total} done" /></span>
			<span data-testid="lane-age">{short(Number(lane.ageMs))} old</span>
			{#if lane.leadMs > 0n}<span data-testid="lane-lead">lead {short(Number(lane.leadMs))}</span>{/if}
		</header>
		<PRTabs label="Lane sections" bind:value={view.tab} items={view.tabs} />
		<div class="min-h-0 overflow-auto px-6 py-4">
			{#if view.tab === 'overview'}
				{#if view.goalDraft !== undefined}
					<form
						class="grid max-w-[720px] gap-2"
						onsubmit={(e) => {
							e.preventDefault();
							void view.saveGoal();
						}}
					>
						<textarea class="{textarea} min-h-40" aria-label="Lane goal (markdown)" bind:value={view.goalDraft}></textarea>
						<div class="flex gap-2">
							<button type="submit" class={btn()}>Save</button>
							<button type="button" class={btn('ghost')} onclick={() => (view.goalDraft = undefined)}>Cancel</button>
						</div>
					</form>
				{:else}
					<div class="anvil-markdown max-w-[720px]" data-testid="lane-goal">
						{#if lane.goal}
							<!-- eslint-disable-next-line svelte/no-at-html-tags -- rendered and sanitized on the server (anvil_core::markdown) -->
							{@html got.goalHtml}
						{:else}
							<p class="text-muted-foreground">No goal statement yet.</p>
						{/if}
					</div>
					<button type="button" class="{btn('ghost')} mt-3" onclick={() => (view.goalDraft = lane.goal)}>Edit</button>
				{/if}
				<!-- Quiet mode hides the lane's goal (kept, and back in Assistant mode). -->
				{#if view.laneGoal?.goal?.goal && assistant()}
					{@const g = view.laneGoal.goal}
					{@const running = g.groups.find((x) => x.state === 'running')}
					<section class="mt-6 grid max-w-[720px] gap-2 rounded-[var(--ds-radius)] border border-border p-3" data-testid="lane-goal-panel">
						<div class="flex flex-wrap items-center gap-2 font-sans text-[13px]">
							<a class="font-medium text-foreground hover:underline" href="{resolve('/local/goal')}?id={encodeURIComponent(g.goal!.id)}">{g.goal!.title}</a>
							<Badge tone="info">{goalWords(g.goal!.state)}</Badge>
							{#if running}<span class="text-muted-foreground" data-testid="lane-goal-running">Group {running.n} running</span>{/if}
						</div>
						<ol class="m-0 grid list-none gap-1.5 p-0">
							{#each g.groups as x (x.n)}
								<li class="grid grid-cols-[2rem_minmax(0,1fr)_auto] items-center gap-2 font-sans text-[12px]" data-testid="lane-goal-group">
									<span class="font-mono text-muted-foreground">{x.n}</span>
									<div class="grid min-w-0 gap-1">
										<div class="flex items-center gap-2">
											<span class="truncate text-foreground">{x.title}</span>
											<span class="font-mono text-[11px] text-muted-foreground">{x.state.replaceAll('_', ' ')}</span>
										</div>
										{#if x.stats}<Stats compact stats={x.stats} tones={STAGE_TONES} words={STAGE_WORDS} />{/if}
									</div>
									<span class="flex gap-2 font-mono text-[11px]">
										{#if x.prUrl}
											<!-- eslint-disable-next-line svelte/no-navigation-without-resolve -- goalPrHref resolves the route -->
											<a class="underline" href={view.groupPr(x.prUrl)} data-testid="lane-goal-pr">PR {prLabel(x.prUrl)}</a>
											<!-- eslint-disable-next-line svelte/no-navigation-without-resolve -- goalPrHref resolves the route -->
											<a class="underline" href={ciHref(view.groupPr(x.prUrl))} data-testid="lane-goal-ci">CI</a>
										{/if}
									</span>
								</li>
							{/each}
						</ol>
					</section>
				{/if}
			{:else if view.tab === 'issues'}
				<ul class="m-0 grid list-none gap-2 p-0">
					{#each got.issues as li (li.issue?.id)}
						{@const i = li.issue!}
						<li class="grid gap-1.5 rounded-[var(--ds-radius)] border border-border p-2.5" data-testid="lane-issue">
							<div class="flex flex-wrap items-center gap-2">
								<a class="font-sans text-[13px] font-medium text-foreground hover:underline" href="{resolve('/local/issue')}?id={encodeURIComponent(i.id)}">{i.title}</a>
								<Badge tone={i.state === 'closed' ? 'closed' : i.state === 'in_progress' ? 'info' : 'open'}>{i.state.replaceAll('_', ' ')}</Badge>
								{#if view.marks[i.id]}{@const m = view.marks[i.id]!}<span data-testid="lane-mark"><Badge tone={m.mark === 'covered' ? 'ok' : m.mark === 'added_after' ? 'warn' : 'draft'}>{markText(m)}</Badge></span>{/if}
								<div class="ml-auto w-48">
									<SelectField
										compact
										ariaLabel="Move {i.title}"
										value=""
										options={[{ value: '', label: 'Move to…', disabled: true }, ...view.others.map((o) => ({ value: String(o.id), label: o.name })), { value: '0', label: 'No lane' }]}
										onchange={(to: string) => void view.move(i, BigInt(to))}
									/>
								</div>
							</div>
							<div class="flex flex-wrap items-center gap-3 font-mono text-[11px] text-muted-foreground">
								{#each assistant() ? runningGoals(view.live, i.id) : [] as g (g.id)}
									<a class="text-[var(--ds-brand)] hover:underline" href="{resolve('/local/goal')}?id={encodeURIComponent(g.id)}" data-testid="lane-goal-link">Goal: {g.title || g.issueTitle} ({goalWords(g.state)})</a>
								{/each}
								{#each li.links as l (l.url)}
									<!-- eslint-disable-next-line svelte/no-navigation-without-resolve -- issuePrHref resolves the route -->
									<a class="underline" href={view.prHref(l)} data-testid="lane-pr">PR {l.repo} {prLabel(l.url)}</a>
									<!-- eslint-disable-next-line svelte/no-navigation-without-resolve -- issuePrHref resolves the route -->
									<a class="underline" href={ciHref(view.prHref(l))} data-testid="lane-ci">CI</a>
								{/each}
							</div>
						</li>
					{:else}
						<li class="text-[13px] text-muted-foreground">No issue in this lane.</li>
					{/each}
				</ul>
				<form
					class="mt-4 flex items-center gap-2"
					onsubmit={(e) => {
						e.preventDefault();
						void view.add(adding).then(() => (adding = ''));
					}}
				>
					<div class="w-80">
						<SelectField ariaLabel="Add an issue" bind:value={adding} options={[{ value: '', label: 'Add an issue from No lane…' }, ...got.unlaned.map((u) => ({ value: u.id, label: u.title }))]} />
					</div>
					<button type="submit" class={btn()} disabled={!adding}>Add</button>
				</form>
			{:else if view.tab === 'progress' && got.progress}
				{@const p = got.progress}
				<div class="grid max-w-[720px] gap-5">
					<div class="flex flex-wrap gap-6 font-sans text-[13px]">
						<span data-testid="lane-done"><b class="text-foreground">{lane.done} of {lane.total}</b> done</span>
						<span data-testid="lane-pace">{p.perWeek > 0 ? `${p.perWeek.toFixed(1)} per week` : 'No pace yet'}</span>
						<span data-testid="lane-finish" title="Expected finish at this pace">{p.finishMs ? `Finish ${utcDay(p.finishMs)}` : '—'}</span>
					</div>
					{#if chart}
						<figure class="m-0 grid gap-1">
							<svg viewBox="0 0 {W} {H}" class="w-full rounded-[var(--ds-radius)] border border-border" role="img" aria-label="Burnup">
								<line x1={chart.today} x2={chart.today} y1={PAD} y2={H - PAD} class="stroke-[var(--ds-meta)]" stroke-width="1" />
								<polyline points={chart.scope} fill="none" class="stroke-muted-foreground" stroke-width="2" />
								<polyline points={chart.done} fill="none" class="stroke-[var(--ds-success)]" stroke-width="2" />
								{#if chart.projection}
									{@const j = chart.projection}
									<line x1={j.x1} y1={j.y1} x2={j.x2} y2={j.y2} class="stroke-[var(--ds-success)]" stroke-width="1.5" stroke-dasharray="5 4" />
								{/if}
								{#each chart.slots as s (s.d.dayMs)}
									<rect
										x={s.x}
										y="0"
										width={s.w}
										height={H}
										fill="transparent"
										tabindex="0"
										role="button"
										aria-label={utcDay(s.d.dayMs)}
										data-testid="burnup-day"
										onmouseenter={() => (view.shownMs = s.d.dayMs)}
										onfocus={() => (view.shownMs = s.d.dayMs)}
									/>
								{/each}
							</svg>
							<figcaption class="flex gap-4 font-mono text-[11px] text-muted-foreground">
								<span>— scope</span><span class="text-[var(--ds-success)]">— done</span><span>┆ today</span>
								{#if view.shownDay}<span class="ml-auto text-foreground" data-testid="burnup-value">{utcDay(view.shownDay.dayMs)}: scope {view.shownDay.scope}, done {view.shownDay.done}</span>{/if}
							</figcaption>
						</figure>
					{/if}
					{#if p.states.length}
						{@const all = p.states.reduce((n, s) => n + s.count, 0)}
						<div class="grid gap-2" data-testid="lane-states">
							<div class="flex h-2 gap-0.5 overflow-hidden rounded-full" role="img" aria-label="Issues by state">
								{#each p.states as s (s.state)}<span class="{toneText(TONES[s.state] ?? 'muted')} min-w-1 bg-current" style:flex-grow={s.count}></span>{/each}
							</div>
							<div class="flex flex-wrap gap-4 font-sans text-[12px] text-muted-foreground">
								{#each p.states as s (s.state)}<span>{s.count} {(WORDS[s.state] ?? s.state).toLowerCase()}</span>{/each}
								<span class="ml-auto">{all} in all</span>
							</div>
						</div>
					{/if}
					{#if p.time}
						<div>
							<h3 class="m-0 font-sans text-[12px] text-muted-foreground">Total time in each state</h3>
							<Stats stats={p.time} tones={TONES} words={WORDS} compact />
							{#if p.time.cycleMs > 0n}<p class="mt-2 mb-0 font-sans text-[12px] text-muted-foreground" data-testid="lane-cycle">Cycle time {short(Number(p.time.cycleMs))} (mean)</p>{/if}
						</div>
					{/if}
					<div>
						<h3 class="m-0 font-sans text-[12px] text-muted-foreground">People</h3>
						<ul class="m-0 mt-2 grid list-none gap-1 p-0">
							{#each p.people as person (person.actor + person.actorRef)}
								<li class="flex gap-3 font-sans text-[12px]" data-testid="lane-person">
									<span class="text-foreground">{personWho(person)}</span>
									<span class="text-muted-foreground">{person.count} closed or decided</span>
									<span class="ml-auto font-mono">{Math.round(person.share * 100)}%</span>
								</li>
							{:else}
								<li class="text-[12px] text-muted-foreground">No issue closed or decided yet.</li>
							{/each}
						</ul>
					</div>
				</div>
			{:else}
				<ol class="m-0 grid list-none gap-1 p-0">
					{#each got.events as e, n (n)}
						<li class="flex flex-wrap items-baseline gap-2 font-sans text-[12px]" data-testid="lane-event">
							<span class="font-mono text-[11px] text-muted-foreground">{new Date(Number(e.event?.atMs ?? 0n)).toLocaleString()}</span>
							<span class="text-foreground">{eventWho(e)}</span>
							<span class="text-muted-foreground">{e.issueId ? e.issueTitle : 'Lane'}</span>
							<span class="font-mono text-[11px]">{e.event?.action}</span>
						</li>
					{:else}
						<li class="text-[13px] text-muted-foreground">Nothing yet.</li>
					{/each}
				</ol>
			{/if}
		</div>
	{/if}
</div>
