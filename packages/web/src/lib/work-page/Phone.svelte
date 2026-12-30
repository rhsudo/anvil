<!--
	The work queue on a phone: Since you left (folded when it is long), then each repository: what it is doing, its controls,
	what runs and what is next, with the buttons that move and remove. Its behaviour is state.svelte.ts's.
-->
<script lang="ts">
	import { resolve } from '$app/paths';
	import { EmptyState, Icon, PhoneRow, PhoneSelect, phone, press, toneText } from '@anvil/design-system';
	import { runsOnLabel } from '#lib/agents.ts';
	import { assistant } from '#lib/mode.svelte.ts';
	import { localPr, prHref, prLabel } from '#lib/prLinks.ts';
	import { byTitle, endedLabel, inboxQuery } from '#lib/since.ts';
	import { kindLabel, sessionName } from '#lib/terminals.svelte.ts';
	import Title from '#lib/Title.svelte';
	import { WorkState, type WorkItem } from '../../client/anvil/v1/work_pb.ts';
	import { CONTROLS, controlWord, isOn, itemKey, PR_WORDS, queuedOf, statusTone, type WorkPage } from './state.svelte.ts';

	let { view }: { view: WorkPage } = $props();

	const when = (ms: bigint) => new Date(Number(ms)).toLocaleString([], { dateStyle: 'medium', timeStyle: 'short' });

	const quiet = 'text-[13px] text-muted-foreground [overflow-wrap:anywhere]';
	const link = 'inline-flex min-h-11 min-w-11 items-center underline [overflow-wrap:anywhere]';
	const name = 'flex min-h-11 items-center font-[550] leading-[1.35] [overflow-wrap:anywhere]';
</script>

{#snippet head(words: string)}<div class={phone.caption}><h3 class={phone.heading}>{words}</h3></div>{/snippet}

{#snippet pr(url: string, state = '')}
	<!-- eslint-disable-next-line svelte/no-navigation-without-resolve -- a Local PR's page, or Forgejo's outside Anvil -->
	<a class={link} href={prHref(url, resolve('/local/pr'))} {...localPr(url) ? {} : { target: '_blank', rel: 'noreferrer' }}>{prLabel(url)} {state}</a>
{/snippet}

{#snippet entry(item: WorkItem, at: number, last: boolean)}
	{@const running = item.state === WorkState.RUNNING}
	<li class="border-b border-border px-4 py-1.5" data-testid="work-item">
		<a class={name} href="{item.laneId ? resolve('/lane') : resolve('/local/issue')}?id={item.laneId || encodeURIComponent(item.issueId)}">{item.title}</a>
		<div class="flex flex-wrap items-center gap-x-2 gap-y-1 {quiet}">
			{#if !running}<span class="font-mono">{at + 1}</span>{/if}
			{#if item.key}<span class="font-mono">{item.key}</span>{/if}
			{#if item.laneId}<span class={phone.tag()}>lane</span>{/if}
			<span class={phone.tag()} data-testid="work-kind">{item.oneShot ? 'one-shot' : 'goal'}</span>
			{#if item.automated}<span class={phone.tag()} data-testid="work-automated">automated</span>{/if}
			{#if assistant()}<span class={phone.tag()} data-testid="work-agent">{runsOnLabel(item)}</span>{/if}
			{#if running}
				{#if assistant()}<span class={phone.tag('info')}>running</span>{/if}
				{#if item.goalId && assistant()}<a class={link} href="{resolve('/local/goal')}?id={encodeURIComponent(item.goalId)}">Goal</a>{/if}
			{:else}
				<span class="ml-auto flex">
					<button type="button" class={phone.iconBtn} aria-label="Move {item.title} up" disabled={view.busy || at === 0} onclick={press(() => view.move(item, at - 1))}><Icon name="arrow-up" size={20} /></button>
					<button type="button" class={phone.iconBtn} aria-label="Move {item.title} down" disabled={view.busy || last} onclick={press(() => view.move(item, at + 1))}><Icon name="arrow-down" size={20} /></button>
					<button type="button" class={phone.iconBtn} aria-label="Remove {item.title} from the queue" disabled={view.busy} onclick={press(() => view.remove(item))}><Icon name="trash" size={20} /></button>
				</span>
			{/if}
		</div>
	</li>
{/snippet}

<Title page="Work queue" />

<div class="flex h-full min-h-0 flex-col font-sans text-[15px] leading-[1.5]">
	<!-- Over the list, not in it: a refused move is seen however far down it was made. -->
	{#if view.error}<p role="alert" class="flex-none border-b border-border px-4 py-2 text-[14px] text-[var(--ds-danger)] [overflow-wrap:anywhere]">{view.error}</p>{/if}
	<div class="min-h-0 flex-1 overflow-y-auto pb-6">
		{#if view.report}
			{@const report = view.report}
			<section aria-label="Since you left" class="border-b border-border">
				<details open={view.rows <= 8}>
					<summary class="min-h-11 touch-manipulation px-4 py-3">
						<h2 class="inline font-[650]">Since you left</h2>
						<span class="block {quiet}">{new Date(view.since).toLocaleString([], { dateStyle: 'medium', timeStyle: 'short' })} · {report.items.length} ran · {report.decisions.length} decided · {report.waits.length} waiting</span>
					</summary>
					{#if !view.rows}<p class="px-4 pb-3 {quiet}">Nothing ran and nothing waits on you.</p>{/if}
					{#if report.items.length}
						<ul aria-label="What ran" class="border-t border-border">
							<!-- A lane's item has no issue: it is its goal. -->
							{#each report.items as item (item.issueId || item.goalId)}
								<li data-testid="since-item" class="border-b border-border px-4 py-1.5 last:border-b-0">
									{#if item.issueId}<a class={name} href="{resolve('/local/issue')}?id={encodeURIComponent(item.issueId)}">{item.title}</a>{:else if assistant()}<a class={name} href="{resolve('/local/goal')}?id={encodeURIComponent(item.goalId)}">{item.title}</a>{:else}<span class={name}>{item.title}</span>{/if}
									<div class="flex flex-wrap items-center gap-x-2 {quiet}">
										<span class={phone.tag()}>{item.state === WorkState.RUNNING ? 'running' : endedLabel(item.ended)}</span>
										{#if item.prUrl}{@render pr(item.prUrl, PR_WORDS[item.prState])}{:else}<span>no PR</span>{/if}
										<span>{when(item.atMs)}</span>
									</div>
								</li>
							{/each}
						</ul>
					{/if}
					<!-- What the point of contact decided is an agent's: Quiet mode hides it (kept, and back in Assistant mode). -->
					{#if report.decisions.length && assistant()}
						{@render head('Decided for you')}
						{#each byTitle(report.decisions) as [title, list] (title)}
							<div data-testid="since-decisions" class="px-4 pb-2">
								<p class="font-[550] [overflow-wrap:anywhere]">{title}</p>
								{#each list as d, i (i)}
									<!-- Its reason opens below it. -->
									<details data-testid="since-decision">
										<summary class="min-h-11 touch-manipulation py-2.5 {quiet}">{d.what} · {when(d.atMs)}</summary>
										{#if d.reason}<p class="pb-2 pl-4 {quiet}">{d.reason}</p>{/if}
									</details>
								{/each}
							</div>
						{/each}
					{/if}
					{#if report.waits.length}
						{@render head('Waits on you')}
						<ul class="border-t border-border">
							{#each report.waits as w, i (i)}
								<li data-testid="since-wait"><PhoneRow title={w.title} sub={w.kind} href="{resolve('/inbox')}?{inboxQuery(w.open)}" /></li>
							{/each}
						</ul>
					{/if}
				</details>
			</section>
		{/if}
		{#if !view.loaded && !view.error}<p class="px-4 py-3 text-[14px] text-muted-foreground" role="status">Loading…</p>{/if}
		{#if view.loaded && !view.repositories.length}
			<EmptyState
				title="Nothing queued"
				text={assistant() ? "Queue an issue from its page, then Start its repository's queue: an agent takes each repository's next one in turn." : 'Queue an issue from its page: the queue keeps its order.'}
			/>
		{/if}
		{#each view.repositories as r (r.cwd)}
			{@const queued = queuedOf(r)}
			{@const running = r.items.filter((i) => i.state === WorkState.RUNNING)}
			{@const o = view.orchestration(r.cwd)}
			{@const contact = view.contact(o)}
			<section id={r.cwd} aria-label={r.name} data-testid="work-repository" class="pt-4">
				<div class="flex flex-wrap items-center gap-x-2 gap-y-1 px-4 pb-2">
					<h2 class="min-w-0 flex-1 text-[17px] font-[650] leading-[1.3] [overflow-wrap:anywhere]">{r.name}</h2>
					<!-- Quiet mode: the queue is a list to order by hand; what runs it (and its budget) is an agent's. -->
					{#if assistant()}<span class={phone.tag()} data-testid="work-control">{controlWord(r.control)}</span>{/if}
				</div>
				<!-- What the queue is doing, or why its head isn't starting: the runner's word, every pass. -->
				{#if r.status}
					{@const st = r.status}
					<div data-testid="work-status" class="px-4 pb-2 text-[14px] [overflow-wrap:anywhere]">
						<p class={toneText(statusTone(st.kind))}>{st.text}</p>
						<div class="flex flex-wrap gap-x-4">
							<!-- eslint-disable-next-line svelte/no-navigation-without-resolve -- main's run or commit on Forgejo, not an app route -->
							{#if st.url}<a class={link} href={st.url} target="_blank" rel="noreferrer">{st.urlIsRun ? "main's run" : "main's commit"}</a>{/if}
							{#if st.issueId}<a class={link} href="{resolve('/local/issue')}?id={encodeURIComponent(st.issueId)}">its fix</a>{/if}
							{#each st.prUrls as url (url)}{@render pr(url)}{/each}
							{#if st.goalId}<a class={link} href="{resolve('/local/goal')}?id={encodeURIComponent(st.goalId)}">Goal</a>{/if}
							{#if st.sessionId}<a class={link} href="{resolve('/local/terminal')}?id={encodeURIComponent(st.sessionId)}">Session</a>{/if}
						</div>
					</div>
				{/if}
				{#if assistant()}
					<div class="flex flex-wrap gap-2 px-4 pb-2">
						{#each CONTROLS as [control, label] (control)}
							<button type="button" class={phone.btn('default', true)} disabled={view.busy || isOn(r, control)} onclick={press(() => view.control(r.cwd, control))}>{label}</button>
						{/each}
					</div>
					{#if r.prLimit > 0}<p class="px-4 pb-2 {quiet}" data-testid="open-prs">{r.openPrs} of {r.prLimit} PRs open</p>{/if}
					{@const agent = view.defaultAgent(r.cwd)}
					<div class="border-t border-border">
						<PhoneSelect label="Default agent" help="Its queued issues and new sessions run on it, unless you name another. Plan councils and reviews run on Settings › AI's." value={agent.value} options={agent.options} onchange={(key: string) => view.setDefaultAgent(r.cwd, key)} />
					</div>
					<div class="border-b border-border px-4 py-3">
						{#if o}
							<p class="flex flex-wrap items-center gap-x-2">
								<span class="font-[550]" data-testid="orchestrating">Orchestrating</span>
								{#if contact}<span class={phone.tag()} data-testid="contact-agent">{kindLabel(contact.kind)}</span>{/if}
								<a class={link} data-testid="contact-session" href="{resolve('/local/terminal')}?id={encodeURIComponent(o.sessionId)}">{contact ? sessionName(contact) : 'its session'}</a>
							</p>
							<p class="pb-2 {quiet}">Stopping adds no more issues and stops the queue after the current goal; nothing queued is removed.</p>
							<button type="button" class={phone.btn('default', true)} disabled={view.busy} onclick={press(() => view.orchestrate(r.cwd, false))}>Stop orchestrating</button>
						{:else}
							<p class="pb-2 {quiet}">Starts the queue; your point of contact's session keeps the 3 most important issues queued and fields their questions, in inbox threads.</p>
							<button type="button" class={phone.btn('default', true)} disabled={view.busy} onclick={press(() => view.orchestrate(r.cwd, true))}>Orchestrate</button>
						{/if}
					</div>
				{/if}
				{#if running.length}
					{@render head('Running')}
					<ul aria-label="Running">{#each running as item (itemKey(item))}{@render entry(item, 0, true)}{/each}</ul>
				{/if}
				{#if queued.length}
					{@render head('Next')}
					<ol aria-label="Next">{#each queued as item, at (itemKey(item))}{@render entry(item, at, at === queued.length - 1)}{/each}</ol>
				{/if}
			</section>
		{/each}
	</div>
</div>
