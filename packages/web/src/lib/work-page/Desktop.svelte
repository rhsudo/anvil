<!-- The work queue on a computer: Since you left, then a section for each repository. Its behaviour is state.svelte.ts's. -->
<script lang="ts">
	import { resolve } from '$app/paths';
	import { Banner, Button, EmptyState, IconButton, press, SelectField, Toolbar, tag } from '@anvil/design-system';
	import { runsOnLabel } from '#lib/agents.ts';
	import { assistant } from '#lib/mode.svelte.ts';
	import { prHref, prLabel } from '#lib/prLinks.ts';
	import { byTitle, endedLabel, inboxQuery } from '#lib/since.ts';
	import { kindLabel, sessionName } from '#lib/terminals.svelte.ts';
	import Title from '#lib/Title.svelte';
	import { WorkState } from '../../client/anvil/v1/work_pb.ts';
	import { CONTROLS, controlWord, isOn, itemKey, PR_WORDS, queuedOf, statusTone, type WorkPage } from './state.svelte.ts';

	let { view }: { view: WorkPage } = $props();

	const when = (ms: bigint) => new Date(Number(ms)).toLocaleString();
</script>

<Title page="Work queue" />

<!-- Its own scroll area: a long queue scrolls under the toolbar, never under the status bar. -->
<div class="grid h-full min-h-0 grid-cols-[minmax(0,1fr)] grid-rows-[auto_auto_minmax(0,1fr)]">
<Toolbar title="Work queue" />
<div>{#if view.error}<Banner tone="danger">{view.error}</Banner>{/if}</div>
<div class="min-h-0 overflow-auto"><div class="flex flex-col gap-6 p-6">
	{#if view.report}
		{@const report = view.report}
		<section aria-label="Since you left" class="rounded-[var(--ds-radius)] border border-border px-4 py-3">
			<!-- A long report starts folded, with its counts. -->
			<details open={view.rows <= 8} class="flex flex-col gap-2">
				<summary class="cursor-pointer">
					<h2 class="m-0 inline text-[15px] font-semibold">Since you left</h2>
					<span class="text-[length:var(--type-control)] text-muted-foreground">
						· {new Date(view.since).toLocaleString()} · {report.items.length} ran · {report.decisions.length} decided · {report.waits.length} waiting</span
					>
				</summary>
				{#if !view.rows}
					<p class="m-0 text-muted-foreground">Nothing ran and nothing waits on you.</p>
				{/if}
				{#if report.items.length}
					<ul class="m-0 mt-2 flex list-none flex-col gap-1 p-0" aria-label="What ran">
						<!-- A lane's item has no issue: it is its goal. -->
						{#each report.items as item (item.issueId || item.goalId)}
							<li data-testid="since-item" class="flex items-center gap-2">
								{#if item.issueId}<a class="min-w-0 truncate" href="{resolve('/local/issue')}?id={item.issueId}">{item.title}</a>{:else if assistant()}<a class="min-w-0 truncate" href="{resolve('/local/goal')}?id={item.goalId}">{item.title}</a>{:else}<span class="min-w-0 truncate">{item.title}</span>{/if}
								<span class={tag}>{item.state === WorkState.RUNNING ? 'running' : endedLabel(item.ended)}</span>
								<!-- eslint-disable-next-line svelte/no-navigation-without-resolve -- the PR on Forgejo -->
								{#if item.prUrl}<a class="shrink-0" href={prHref(item.prUrl, resolve('/local/pr'))}>{prLabel(item.prUrl)} {PR_WORDS[item.prState] ?? ''}</a>{:else}<span class="shrink-0 text-muted-foreground">no PR</span>{/if}
								<span class="shrink-0 text-[length:var(--type-control)] text-muted-foreground">{when(item.atMs)}</span>
							</li>
						{/each}
					</ul>
				{/if}
				<!-- What the point of contact decided is an agent's: Quiet mode hides it (kept, and back in Assistant mode). -->
				{#if report.decisions.length && assistant()}
					<h3 class="m-0 mt-2 text-[13px] font-semibold">Decided for you</h3>
					{#each byTitle(report.decisions) as [title, list] (title)}
						<div data-testid="since-decisions" class="flex flex-col">
							<span class="truncate">{title}</span>
							{#each list as d, i (i)}
								<!-- One line each; its reason opens below it. -->
								<details data-testid="since-decision" class="pl-4">
									<summary class="cursor-pointer text-muted-foreground">
										{d.what} <span class="text-[length:var(--type-control)]">· {when(d.atMs)}</span>
									</summary>
									{#if d.reason}<p class="m-0 pl-4 text-muted-foreground">{d.reason}</p>{/if}
								</details>
							{/each}
						</div>
					{/each}
				{/if}
				{#if report.waits.length}
					<h3 class="m-0 mt-2 text-[13px] font-semibold">Waits on you</h3>
					<ul class="m-0 flex list-none flex-col gap-1 p-0">
						{#each report.waits as w, i (i)}
							<li data-testid="since-wait" class="flex items-center gap-2">
								<a class="min-w-0 truncate" href="{resolve('/inbox')}?{inboxQuery(w.open)}">{w.title}</a>
								<span class={tag}>{w.kind}</span>
							</li>
						{/each}
					</ul>
				{/if}
			</details>
		</section>
	{/if}
	{#if view.loaded && !view.repositories.length}
		<EmptyState
			title="Nothing queued"
			text={assistant() ? "Queue an issue from its page, then Start its repository's queue: an agent takes each repository's next one in turn." : 'Queue an issue from its page: the queue keeps its order.'}
		/>
	{/if}
	{#each view.repositories as r (r.cwd)}
		{@const queued = queuedOf(r)}
		{@const o = view.orchestration(r.cwd)}
		{@const contact = view.contact(o)}
		<section id={r.cwd} aria-label={r.name} data-testid="work-repository" class="flex flex-col rounded-[var(--ds-radius)] border border-border">
			<div class="flex items-center gap-2 border-b border-border px-4 py-2">
				<h2 class="m-0 min-w-0 flex-1 truncate text-[15px] font-semibold" title={r.cwd}>{r.name}</h2>
				<!-- Quiet mode: the queue is a list to order by hand; what runs it (and its budget) is an agent's. -->
				{#if assistant()}
				{#if r.prLimit > 0}<span class="font-mono text-[12px] text-muted-foreground" data-testid="open-prs">{r.openPrs} of {r.prLimit} PRs open</span>{/if}
				<span class={tag} data-testid="work-control">{controlWord(r.control)}</span>
				{#each CONTROLS as [control, label] (control)}
					<Button disabled={view.busy || isOn(r, control)} onclick={press(() => view.control(r.cwd, control))}>{label}</Button>
				{/each}
				{#if o}
					<span class="font-mono text-[12px] text-muted-foreground" data-testid="orchestrating">Orchestrating</span>
					{#if contact}<span class={tag} data-testid="contact-agent">{kindLabel(contact.kind)}</span>{/if}
					<a class="text-[length:var(--type-control)] underline-offset-2 hover:underline" data-testid="contact-session" href="{resolve('/local/terminal')}?id={encodeURIComponent(o.sessionId)}">{contact ? sessionName(contact) : 'its session'}</a>
					<Button title="Stops adding issues and stops the queue after the current goal; nothing queued is removed" disabled={view.busy} onclick={press(() => view.orchestrate(r.cwd, false))}>Stop orchestrating</Button>
				{:else}
					<Button title="Starts the queue; your point of contact's session keeps the 3 most important issues queued and fields their questions, in inbox threads" disabled={view.busy} onclick={press(() => view.orchestrate(r.cwd, true))}>Orchestrate</Button>
				{/if}
				{/if}
			</div>
			<!-- What the queue is doing, or why its head isn't starting: the runner's word, every pass. -->
			{#if r.status}
				{@const st = r.status}
				<div data-testid="work-status" class="border-b border-border">
					<Banner tone={statusTone(st.kind)}>
						<span>{st.text}</span>
						<!-- eslint-disable-next-line svelte/no-navigation-without-resolve -- main's run or commit on Forgejo, not an app route -->
						{#if st.url}<a class="underline-offset-2 hover:underline" href={st.url} target="_blank" rel="noreferrer">{st.urlIsRun ? "main's run" : "main's commit"}</a>{/if}
						{#if st.issueId}<a class="underline-offset-2 hover:underline" href="{resolve('/local/issue')}?id={encodeURIComponent(st.issueId)}">its fix</a>{/if}
						<!-- eslint-disable-next-line svelte/no-navigation-without-resolve -- a PR on Forgejo, or the resolved Local PR page -->
						{#each st.prUrls as url (url)}<a class="underline-offset-2 hover:underline" href={prHref(url, resolve('/local/pr'))}>{prLabel(url)}</a>{/each}
						{#if st.goalId}<a class="underline-offset-2 hover:underline" href="{resolve('/local/goal')}?id={encodeURIComponent(st.goalId)}">Goal</a>{/if}
						{#if st.sessionId}<a class="underline-offset-2 hover:underline" href="{resolve('/local/terminal')}?id={encodeURIComponent(st.sessionId)}">Session</a>{/if}
					</Banner>
				</div>
			{/if}
			{#if assistant()}
				{@const agent = view.defaultAgent(r.cwd)}
				<div class="flex items-center gap-3 border-b border-border px-4 py-2 text-[length:var(--type-control)]">
					<span class="text-muted-foreground" title="Its queued issues and new sessions run on it, unless you name another. Plan councils and reviews run on Settings › AI's.">Default agent</span>
					<div class="w-80 min-w-0"><SelectField ariaLabel="{r.name}'s default agent" compact value={agent.value} options={agent.options} onchange={(key: string) => view.setDefaultAgent(r.cwd, key)} /></div>
				</div>
			{/if}
			<ol class="m-0 list-none p-0">
				{#each r.items as item (itemKey(item))}
					{@const at = queued.indexOf(item)}
					<li data-testid="work-item" class="flex h-10 items-center gap-3 border-b border-border/50 px-4 last:border-b-0">
						<span class="w-6 text-right font-mono text-[11px] text-muted-foreground">{item.state === WorkState.RUNNING ? '▶' : at + 1}</span>
						{#if item.laneId}
							<a class="min-w-0 flex-1 truncate" href="{resolve('/lane')}?id={item.laneId}">{item.title}</a>
							<span class={tag} title="A lane's goal: its plan's groups finish the lane's issues">lane</span>
						{:else}
							<a class="min-w-0 flex-1 truncate" href="{resolve('/local/issue')}?id={item.issueId}">{item.title}</a>
						{/if}
						<span class={tag} data-testid="work-kind">{item.oneShot ? 'one-shot' : 'goal'}</span>
						{#if item.automated}<span class={tag} data-testid="work-automated" title="Anvil made this issue">automated</span>{/if}
						{#if item.key}<span class="font-mono text-[11px] text-muted-foreground">{item.key}</span>{/if}
						{#if assistant()}<span class={tag} data-testid="work-agent" title="The agent it runs on">{runsOnLabel(item)}</span>{/if}
						{#if item.state === WorkState.RUNNING}
							{#if assistant()}<span class={tag}>running</span>{/if}
							{#if item.goalId && assistant()}<a class="text-[length:var(--type-control)]" href="{resolve('/local/goal')}?id={item.goalId}">Goal</a>{/if}
						{:else}
							<IconButton icon="arrow-up" label="Move {item.title} up" disabled={view.busy || at === 0} onclick={press(() => view.move(item, at - 1))} />
							<IconButton icon="arrow-down" label="Move {item.title} down" disabled={view.busy || at === queued.length - 1} onclick={press(() => view.move(item, at + 1))} />
							<IconButton icon="trash" label="Remove {item.title} from the queue" disabled={view.busy} onclick={press(() => view.remove(item))} />
						{/if}
					</li>
				{/each}
			</ol>
		</section>
	{/each}
</div>
</div>
</div>
