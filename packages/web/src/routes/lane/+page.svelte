<!--
	One lane (`?id=`), reached from its row on the Goals board: its name, its state as Anvil derives it from its issues
	(planned, active, done, archived), when work started, done of total, its age and lead time. Overview shows its goal
	statement and edits it; Issues lists its issues with their running goals, PRs and CI (each one click away), moves one to
	another lane or to No lane, and adds one of the repository's open issues in no lane, through the same SetIssueLane the
	board and the issue page use; Activity is the lane's own changes and its issues', newest first. Progress shows done of
	total, the pace per week and the expected finish, a burnup (scope and done per UTC day, a dashed projection, today
	marked, a day's values on hover), its issues by state, the total time in each state with the mean cycle time, and who
	closed or decided its issues. Overview also shows the lane's goal (GetLaneGoal): its stage, the running group, a stage
	bar per group and each group's PR and CI; Issues marks each issue against it (covered by a group, added after, or
	running separately), as Anvil computes it. Every number is Anvil's (anvil_core::lanes); this page only draws it. Set up goal (shown
	while the lane isn't archived and has no goal being set up or worked on) starts a setup session for the whole lane, with
	Claude Code or pi, and shows it in the dock. Each action calls Anvil, then reads the lane again.
-->
<script lang="ts">
	import { page } from '$app/state';
	import { resolve } from '$app/paths';
	import { ConnectError } from '@connectrpc/connect';
	import { Badge, Banner, btn, ProgressBar, PRTabs, SelectField, SplitButton, textarea, toneText, Toolbar, type Tone } from '@anvil/design-system';
	import { showInDock } from '#lib/terminals.svelte.ts';
	import { goal as goals, issue as issues, work } from '#lib/api.ts';
	import { short } from '#lib/duration.ts';
	import { ciHref, goalPrHref, issuePrHref, prLabel } from '#lib/prLinks.ts';
	import { STAGE_TONES, STAGE_WORDS } from '#lib/goalStages.ts';
	import { prParams } from '#lib/links.ts';
	import { runningGoals } from '#lib/board.ts';
	import PiModel from '#lib/PiModel.svelte';
	import Stats from '#lib/Stats.svelte';
	import { assistant } from '#lib/mode.svelte.ts';
	import type { GetLaneGoalResponse, Goal } from '../../client/anvil/v1/goal_pb.ts';
	import type { BurnupDay, GetLaneResponse, Issue, Lane, LaneEvent, LanePerson } from '../../client/anvil/v1/issue_pb.ts';

	const id = $derived(page.url.searchParams.get('id') ?? '');
	let got = $state<GetLaneResponse>();
	let others = $state<Lane[]>([]);
	let live = $state<Goal[]>([]);
	let laneGoal = $state<GetLaneGoalResponse>();
	let error = $state('');
	let tab = $state('overview');

	async function load() {
		if (!id) return;
		try {
			got = await issues.getLane({ id: BigInt(id) });
			const path = got.path;
			const [lanes, all, mine] = await Promise.all([issues.listLanes({ cwd: path }), goals.listGoals({}), goals.getLaneGoal({ laneId: BigInt(id) })]);
			others = lanes.lanes.filter((l) => String(l.id) !== id);
			live = all.goals;
			laneGoal = mine;
		} catch (e) {
			error = ConnectError.from(e).rawMessage;
		}
	}
	$effect(() => {
		void id;
		void load();
	});

	/** Calls Anvil, then reads the lane again; a refusal stays in the banner. */
	async function act(call: () => Promise<unknown>) {
		error = '';
		try {
			await call();
		} catch (e) {
			error = ConnectError.from(e).rawMessage;
		}
		await load();
	}

	// Set up goal: shown while the lane isn't archived and no goal of its own is being set up or worked on.
	const LIVE = ['setup', 'ready'];
	const canSetUp = $derived(!!got?.lane && !got.lane.archived && !live.some((g) => String(g.laneId) === id && LIVE.includes(g.progress)));
	// Add to queue: once the lane's goal is ready (its plan approved); Anvil refuses a second add with its reason.
	const canQueue = $derived(!!got?.lane && !got.lane.archived && live.some((g) => String(g.laneId) === id && g.progress === 'ready'));
	let cli = $state<'claude' | 'pi'>('claude');
	let piModel = $state('');
	let starting = $state(false);
	const setUpItems = $derived([
		{ caption: 'CLI' },
		{ label: 'Claude Code', hint: cli === 'claude' ? '✓' : undefined, onselect: () => (cli = 'claude') },
		{ label: 'pi', hint: cli === 'pi' ? '✓' : undefined, onselect: () => (cli = 'pi') }
	]);
	async function setUpGoal() {
		starting = true;
		await act(async () => {
			const r = await goals.startLaneSetup({ laneId: BigInt(id), kind: cli, model: cli === 'pi' ? piModel : '' });
			showInDock(r.sessionId);
		});
		starting = false;
	}

	let goalDraft = $state<string>();
	const saveGoal = (text: string) =>
		act(async () => {
			await issues.setLaneGoal({ id: BigInt(id), goal: text });
			goalDraft = undefined;
		});
	const setLane = (i: Issue, laneId: bigint) => act(() => issues.setIssueLane({ id: i.id, laneId, priority: i.priority }));
	let adding = $state('');

	// Progress: the issue page's tones and words for issue states.
	const TONES: Record<string, Tone> = { open: 'muted', in_progress: 'warn', closed: 'open', parked: 'draft' };
	const WORDS: Record<string, string> = { open: 'Open', in_progress: 'In progress', closed: 'Closed', parked: 'Parked' };
	const utcDay = (ms: bigint | number) => new Date(Number(ms)).toLocaleDateString(undefined, { timeZone: 'UTC' });
	const personWho = (p: LanePerson) => (p.actor === 'reader' ? 'You' : p.actor === 'session' ? `Session ${p.actorRef.slice(0, 8)}` : p.actorRef);
	// The burnup's frame: x from the first day to the later of now and the finish, y from 0 to the largest scope.
	const W = 600,
		H = 180,
		PAD = 8;
	const chart = $derived.by(() => {
		const p = got?.progress;
		const days = p?.burnup ?? [];
		if (!p || !days.length) return undefined;
		const now = Date.now();
		const x0 = Number(days[0].dayMs);
		const x1 = Math.max(now, Number(p.finishMs), x0 + 86_400_000);
		const top = Math.max(1, ...days.map((d) => d.scope));
		const x = (ms: number) => PAD + ((ms - x0) / (x1 - x0)) * (W - 2 * PAD);
		const y = (n: number) => H - PAD - (n / top) * (H - 2 * PAD);
		const line = (f: (d: BurnupDay) => number) => days.map((d) => `${x(Number(d.dayMs))},${y(f(d))}`).join(' ');
		const last = days[days.length - 1];
		return {
			scope: line((d) => d.scope),
			done: line((d) => d.done),
			today: x(now),
			projection: p.finishMs ? { x1: x(now), y1: y(last.done), x2: x(Number(p.finishMs)), y2: y(last.scope) } : undefined,
			slots: days.map((d) => ({ d, x: x(Number(d.dayMs)), w: Math.max(2, x(Number(d.dayMs) + 86_400_000) - x(Number(d.dayMs))) }))
		};
	});
	// The hovered day by its date, so a reload shows the new numbers for it.
	let shownMs = $state<bigint>();
	const shownDay = $derived(got?.progress?.burnup.find((d) => d.dayMs === shownMs));
	const STATE: Record<string, Tone> = { planned: 'draft', active: 'info', done: 'merged', archived: 'closed' };
	const lane = $derived(got?.lane);
	const day = (ms: bigint) => new Date(Number(ms)).toLocaleDateString();
	const who = (e: LaneEvent) => (e.event?.actor === 'reader' ? 'You' : e.event?.actor === 'session' ? `Session ${e.event.actorRef.slice(0, 8)}` : (e.event?.actorRef ?? ''));
	const prPage = (repo: string, n: bigint) => resolve('/pr/[owner]/[repo]/[index]', prParams(repo, n));
	const prHref = (l: { url: string; repo: string; number: bigint }) => issuePrHref(l, prPage, resolve('/local/pr'));
	const groupPr = (url: string) => goalPrHref(url, prPage, resolve('/local/pr'));
	const marks = $derived(new Map((laneGoal?.marks ?? []).map((m) => [m.issueId, m])));
	const MARK_WORDS: Record<string, string> = { covered: 'Covered', added_after: 'Added after', running_separately: 'Running separately' };
	const markText = (m: { mark: string; group: number; goalSlug: string }) =>
		m.mark === 'covered' ? `Covered · group ${m.group}` : m.mark === 'running_separately' ? `Running separately (${m.goalSlug})` : (MARK_WORDS[m.mark] ?? m.mark);
</script>

<svelte:head><title>{lane?.name ?? 'Lane'} · Anvil</title></svelte:head>

<!-- Five rows: the toolbar, the error, the header, the tabs, then the tab that scrolls. -->
<div class="grid h-full min-h-0 grid-cols-[minmax(0,1fr)] grid-rows-[auto_auto_auto_auto_minmax(0,1fr)]">
	<Toolbar title={lane?.name ?? 'Lane'} sub={got?.path ?? ''}>
		{#if canSetUp && assistant() && cli === 'pi'}<PiModel bind:value={piModel} disabled={starting} />{/if}
		{#if canSetUp && assistant()}<SplitButton label="Set up goal with {cli === 'claude' ? 'Claude Code' : 'pi'}" items={setUpItems} disabled={starting} onclick={setUpGoal} />{/if}
		{#if canQueue}<button class={btn('ghost')} onclick={() => act(() => work.addWork({ laneId: BigInt(id) }))}>Add to queue</button>{/if}
		<a class={btn('ghost')} href={resolve('/issues')}>Board</a>
	</Toolbar>
	<div>{#if error}<Banner tone="danger" icon="alert">{error}</Banner>{/if}</div>
	{#if got && lane}
		<header class="flex flex-wrap items-center gap-3 border-b border-border px-6 py-3 font-mono text-[12px] text-muted-foreground">
			<span data-testid="lane-state"><Badge tone={STATE[got.state] ?? 'draft'}>{got.state}</Badge></span>
			<span data-testid="lane-started">{got.startedMs ? `Started ${day(got.startedMs)}` : 'Not started'}</span>
			<span data-testid="lane-progress">{lane.done} of {lane.total}</span>
			<span class="w-32"><ProgressBar value={lane.total ? (100 * lane.done) / lane.total : 0} label="{lane.done} of {lane.total} done" /></span>
			<span data-testid="lane-age">{short(Number(lane.ageMs))} old</span>
			{#if lane.leadMs > 0n}<span data-testid="lane-lead">lead {short(Number(lane.leadMs))}</span>{/if}
		</header>
		<PRTabs
			label="Lane sections"
			bind:value={tab}
			items={[
				{ id: 'overview', label: 'Overview' },
				{ id: 'issues', label: 'Issues', count: got.issues.length },
				{ id: 'activity', label: 'Activity', count: got.events.length },
				{ id: 'progress', label: 'Progress' }
			]}
		/>
		<div class="min-h-0 overflow-auto px-6 py-4">
			{#if tab === 'overview'}
				{#if goalDraft !== undefined}
					<form
						class="grid max-w-[720px] gap-2"
						onsubmit={(e) => {
							e.preventDefault();
							void saveGoal(goalDraft ?? '');
						}}
					>
						<textarea class="{textarea} min-h-40" aria-label="Lane goal (markdown)" bind:value={goalDraft}></textarea>
						<div class="flex gap-2">
							<button type="submit" class={btn()}>Save</button>
							<button type="button" class={btn('ghost')} onclick={() => (goalDraft = undefined)}>Cancel</button>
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
					<button type="button" class="{btn('ghost')} mt-3" onclick={() => (goalDraft = lane.goal)}>Edit</button>
				{/if}
				<!-- Quiet mode hides the lane's goal (kept, and back in Assistant mode). -->
				{#if laneGoal?.goal?.goal && assistant()}
					{@const g = laneGoal.goal}
					{@const running = g.groups.find((x) => x.state === 'running')}
					<section class="mt-6 grid max-w-[720px] gap-2 rounded-[var(--ds-radius)] border border-border p-3" data-testid="lane-goal-panel">
						<div class="flex flex-wrap items-center gap-2 font-sans text-[13px]">
							<a class="font-medium text-foreground hover:underline" href="{resolve('/local/goal')}?id={encodeURIComponent(g.goal!.id)}">{g.goal!.title}</a>
							<Badge tone="info">{g.goal!.progress.replaceAll('_', ' ')}</Badge>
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
											<a class="underline" href={groupPr(x.prUrl)} data-testid="lane-goal-pr">PR {prLabel(x.prUrl)}</a>
											<!-- eslint-disable-next-line svelte/no-navigation-without-resolve -- goalPrHref resolves the route -->
											<a class="underline" href={ciHref(groupPr(x.prUrl))} data-testid="lane-goal-ci">CI</a>
										{/if}
									</span>
								</li>
							{/each}
						</ol>
					</section>
				{/if}
			{:else if tab === 'issues'}
				<ul class="m-0 grid list-none gap-2 p-0">
					{#each got.issues as li (li.issue?.id)}
						{@const i = li.issue!}
						<li class="grid gap-1.5 rounded-[var(--ds-radius)] border border-border p-2.5" data-testid="lane-issue">
							<div class="flex flex-wrap items-center gap-2">
								<a class="font-sans text-[13px] font-medium text-foreground hover:underline" href="{resolve('/local/issue')}?id={encodeURIComponent(i.id)}">{i.title}</a>
								<Badge tone={i.state === 'closed' ? 'closed' : i.state === 'in_progress' ? 'info' : 'open'}>{i.state.replaceAll('_', ' ')}</Badge>
								{#if marks.get(i.id)}{@const m = marks.get(i.id)!}<span data-testid="lane-mark"><Badge tone={m.mark === 'covered' ? 'ok' : m.mark === 'added_after' ? 'warn' : 'draft'}>{markText(m)}</Badge></span>{/if}
								<div class="ml-auto w-48">
									<SelectField
										compact
										ariaLabel="Move {i.title}"
										value=""
										options={[{ value: '', label: 'Move to…', disabled: true }, ...others.map((o) => ({ value: String(o.id), label: o.name })), { value: '0', label: 'No lane' }]}
										onchange={(to: string) => void setLane(i, BigInt(to))}
									/>
								</div>
							</div>
							<div class="flex flex-wrap items-center gap-3 font-mono text-[11px] text-muted-foreground">
								{#each assistant() ? runningGoals(live, i.id) : [] as g (g.id)}
									<a class="text-[var(--ds-brand)] hover:underline" href="{resolve('/local/goal')}?id={encodeURIComponent(g.id)}" data-testid="lane-goal-link">Goal: {g.title || g.issueTitle} ({g.progress.replaceAll('_', ' ')})</a>
								{/each}
								{#each li.links as l (l.url)}
									<!-- eslint-disable-next-line svelte/no-navigation-without-resolve -- issuePrHref resolves the route -->
									<a class="underline" href={prHref(l)} data-testid="lane-pr">PR {l.repo} {prLabel(l.url)}</a>
									<!-- eslint-disable-next-line svelte/no-navigation-without-resolve -- issuePrHref resolves the route -->
									<a class="underline" href={ciHref(prHref(l))} data-testid="lane-ci">CI</a>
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
						const i = got?.unlaned.find((x) => x.id === adding);
						if (i) void setLane(i, BigInt(id)).then(() => (adding = ''));
					}}
				>
					<div class="w-80">
						<SelectField ariaLabel="Add an issue" bind:value={adding} options={[{ value: '', label: 'Add an issue from No lane…' }, ...got.unlaned.map((u) => ({ value: u.id, label: u.title }))]} />
					</div>
					<button type="submit" class={btn()} disabled={!adding}>Add</button>
				</form>
			{:else if tab === 'progress' && got.progress}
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
										onmouseenter={() => (shownMs = s.d.dayMs)}
										onfocus={() => (shownMs = s.d.dayMs)}
									/>
								{/each}
							</svg>
							<figcaption class="flex gap-4 font-mono text-[11px] text-muted-foreground">
								<span>— scope</span><span class="text-[var(--ds-success)]">— done</span><span>┆ today</span>
								{#if shownDay}<span class="ml-auto text-foreground" data-testid="burnup-value">{utcDay(shownDay.dayMs)}: scope {shownDay.scope}, done {shownDay.done}</span>{/if}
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
							<span class="text-foreground">{who(e)}</span>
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
