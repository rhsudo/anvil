<!--
	One issue on a phone, top to bottom: what it is with its goal under the title, its properties, a goal's start, pull
	requests, queue, stats, details and activity, over the comment at the foot of the screen. What needs a choice or a text asks in a sheet, and the rest of what
	can be done is in the top bar's menu. Its behaviour is state.svelte.ts's.
-->
<script lang="ts">
	import { resolve } from '$app/paths';
	import { Icon, PhoneComposer, PhoneRow, PhoneSelect, PhoneSheet, PhoneSwitch, PhoneTextField, phone, press } from '@anvil/design-system';
	import { agentKey } from '#lib/agents.ts';
	import { goalWords } from '#lib/board.ts';
	import { fences } from '#lib/diagrams/fences.ts';
	import { compact } from '#lib/duration.ts';
	import { assistant } from '#lib/mode.svelte.ts';
	import TopBar from '#lib/shell/TopBar.svelte';
	import Stats from '#lib/Stats.svelte';
	import Title from '#lib/Title.svelte';
	import { STATE_TONES, STATE_WORDS } from './activity.ts';
	import { IssueEditing } from './edit.svelte.ts';
	import { IssueMoves } from './moves.svelte.ts';
	import PhoneActivity from './PhoneActivity.svelte';
	import PhoneProperties from './PhoneProperties.svelte';
	import type { IssuePage } from './state.svelte.ts';

	let { view }: { view: IssuePage } = $props();

	const { got, issue, place, workable } = $derived(view);
	const moves = new IssueMoves(() => view.issue!);
	let menu = $state(false);
	let editing = $state(false);
	/** The title and text being edited: a sheet closed by a stray tap opens again on what was typed. */
	let draft = $state<{ of: string; form: IssueEditing }>();
	let talk = $state<HTMLElement>();

	const sheetOpen = $derived(menu || editing || view.choosing || view.linking || !!moves.pending);
	const startWords = $derived(view.mode === 'setup' ? 'Set up goal' : 'One-shot');
	const places = $derived(place === 0 ? 'Running from the work queue' : `Queued: ${place === 1 ? 'next' : `number ${place}`} in its repository`);

	function edit() {
		if (!issue) return;
		if (draft?.of !== issue.id || !draft.form.changed) draft = { of: issue.id, form: new IssueEditing(issue) };
		menu = false;
		editing = true;
	}
	function endEdit() {
		editing = false;
		draft = undefined;
	}
	/** The menu closes once it is done; a refusal shows in it. */
	async function choose(does: Promise<boolean>) {
		if (await does) menu = false;
	}
	function ask(what: 'closed' | 'parked') {
		menu = false;
		moves.error = '';
		moves.pending = what;
	}
	async function comment() {
		if (await view.addComment()) talk?.scrollIntoView({ block: 'start' });
	}

	const TAGS: Record<string, Parameters<typeof phone.tag>[0]> = { in_progress: 'info', closed: 'ok', parked: 'warn' };
	const quiet = 'text-[14px] text-muted-foreground [overflow-wrap:anywhere]';
	const section = 'border-t border-border';
	const link = 'inline-flex min-h-11 items-center underline';
</script>

{#snippet refused(error: string)}
	{#if error}<p role="alert" class="px-4 py-2 text-[14px] text-[var(--ds-danger)] [overflow-wrap:anywhere]">{error}</p>{/if}
{/snippet}

{#snippet head(words: string)}<div class={phone.caption}><h2 class={phone.heading}>{words}</h2></div>{/snippet}

<Title page={issue?.title ?? 'Issue'} />
<TopBar sub={issue && [issue.key, issue.type].filter(Boolean).join(' · ')}>
	<button type="button" class={phone.iconBtn} aria-label="Issue actions" aria-haspopup="dialog" disabled={!issue} onclick={() => ((view.error = moves.error = ''), (menu = true))}><Icon name="more" size={22} /></button>
</TopBar>

<div class="flex h-full min-h-0 flex-col font-sans text-[15px] leading-[1.5]">
	{#if view.streamError}<p role="status" class="flex-none px-4 py-2 text-[13px] text-[var(--ds-warning)]">Reconnecting: {view.streamError}</p>{/if}
	{#if got && issue}
		{@const i = issue}
		<div class="min-h-0 flex-1 overflow-y-auto pb-6">
			<section class="grid grid-cols-[minmax(0,1fr)] gap-3 p-4" aria-label="Issue">
				<h2 class="text-[20px] leading-[1.3] font-[650] [overflow-wrap:anywhere]">{i.title}</h2>
				<div class="flex flex-wrap gap-2">
					{#if i.state}<span class={phone.tag(TAGS[i.state])} data-testid="issue-state">{i.state.replaceAll('_', ' ')}</span>{/if}
					{#if i.automated}<span class={phone.tag()} data-testid="issue-automated">automated</span>{/if}
					{#if view.deferred}<span class={phone.tag()} data-testid="issue-deferred">deferred</span>{/if}
				</div>
				{#if i.archivedMs}<p class={quiet}>Archived {new Date(Number(i.archivedMs)).toLocaleString()}</p>{/if}
				{#if view.goals.length && assistant()}
					<div class="-mx-4 border-t border-border">
						{#each view.goals as g (g.id)}
							<PhoneRow title="Goal: {g.title}" sub={[goalWords(g.state), compact(g.stats, Date.now())].filter(Boolean).join(' · ')} href="{resolve('/local/goal')}?id={encodeURIComponent(g.id)}" />
						{/each}
					</div>
				{/if}
				<!-- eslint-disable-next-line svelte/no-at-html-tags -- rendered and sanitized on the server (anvil_core::markdown) -->
				<div {@attach fences} class="anvil-markdown [overflow-wrap:anywhere]" data-testid="issue-body">{@html got.bodyHtml}</div>
				{#if i.replaces}<p class={quiet} data-testid="issue-replaces">Was: {i.replaces}</p>{/if}
			</section>

			<section class={section} aria-label="Properties">
				{@render head('Properties')}
				{#key i.id}<PhoneProperties issue={i} onchange={view.changed} />{/key}
				{#if workable}
					<div class="px-4 pt-3 pb-4">
						<button type="button" class="{phone.btn()} w-full" disabled={view.busy} onclick={press(view.startWork)}>Start work in a worktree</button>
						<p class="{quiet} pt-1.5">A new branch for this issue, with a shell there.</p>
					</div>
				{/if}
			</section>

			{#if view.startable && assistant()}
				<section class={section} aria-label="Goal">
					{@render head('Goal')}
					<div class="px-4 pt-1 pb-4"><button type="button" class="{phone.btn('primary')} w-full" aria-haspopup="dialog" onclick={view.choose}>{startWords}</button></div>
				</section>
			{/if}

			<section class={section} aria-label="Pull requests">
				{@render head('Pull requests')}
				{#each got.links as l (l.url)}
					<div data-testid="issue-link"><PhoneRow one title="{l.url.startsWith('local:') ? 'Local PR' : l.repo}#{l.number}" href={view.prHref(l)} /></div>
				{/each}
				<div class="px-4 pt-1 pb-4 {got.links.length ? 'mt-3' : ''}"><button type="button" class="{phone.btn()} w-full" aria-haspopup="dialog" onclick={() => ((view.error = ''), void view.openLinking())}>Link a pull request</button></div>
			</section>

			{#if workable}
				<section class={section} aria-label="Queue">
					{@render head('Queue')}
					<div class="px-4 pb-3">
						{#if place >= 0}<a data-testid="queued" class={link} href={resolve('/work')}>{places}{view.queuedOneShot && assistant() ? ', as a one-shot' : ''}</a>{/if}
						{#if view.groomed}<p class={quiet} data-testid="issue-groomed">Ready for work: {view.groomed}</p>{/if}
						{#if !i.ready && view.runningGoal}<a data-testid="still-running" class={link} href="{resolve('/local/goal')}?id={encodeURIComponent(view.runningGoal)}">Still running: end its goal to stop it</a>{/if}
						{#if i.ready && place < 0 && !view.approved && !view.oneShots && assistant()}<p class={quiet} data-testid="queue-needs-goal">A Work or Idea issue queues once you have set up its goal: its interview, facts and plan.</p>{/if}
						<div class="flex flex-wrap gap-2.5 pt-2">
							{#if !i.ready}
								<button type="button" class={phone.btn('primary')} disabled={view.busy} onclick={press(() => view.markReady(true))}>Mark ready for work</button>
							{:else}
								{#if place < 0}
									<!-- An approved goal runs as it is when its turn comes. -->
									{#if view.approved}
										<button type="button" class={phone.btn('primary')} disabled={view.busy} onclick={press(() => view.enqueue(false))}>Queue</button>
										<button type="button" class={phone.btn()} disabled={view.busy} onclick={press(() => view.enqueue(true))}>Queue next</button>
									{/if}
									{#if view.oneShots && !view.live && assistant()}<button type="button" class={phone.btn()} disabled={view.busy} onclick={press(() => view.enqueue(false, true))}>Queue as one-shot</button>{/if}
								{/if}
								<button type="button" class={phone.btn()} disabled={view.busy} onclick={press(() => view.markReady(false))}>Not ready</button>
							{/if}
						</div>
					</div>
					{#if i.ready || place >= 0}
						<div class={phone.fields}>
							<PhoneSwitch label="I merge this one" help="You merge its pull request, never the point of contact." checked={view.readerMerges} onchange={view.setReaderMerges} />
							<!-- A running item's agent is set; a pool run clears the pick. -->
							{#if assistant()}<PhoneSelect label="Agent" disabled={place === 0} value={view.picked ? agentKey(view.picked) : ''} options={view.agentOptions} onchange={view.pickAgent} />{/if}
						</div>
					{/if}
				</section>
			{/if}

			{#if got.stats?.timeline.length}<section class={section} aria-label="Stats"><Stats phone stats={got.stats} tones={STATE_TONES} words={STATE_WORDS} /></section>{/if}

			<section class={section} aria-label="Details">
				{@render head('Details')}
				<dl class="grid grid-cols-[72px_minmax(0,1fr)] gap-x-3 gap-y-2 px-4 pb-4 text-[14px]">
					<dt class="text-muted-foreground">Folder</dt><dd class="font-mono text-[13px] [overflow-wrap:anywhere]">{i.cwd}</dd>
					<dt class="text-muted-foreground">Created</dt><dd>{new Date(Number(i.createdMs)).toLocaleString()}</dd>
				</dl>
				{#if i.forgejoUrl}
					<!-- eslint-disable-next-line svelte/no-navigation-without-resolve -- Forgejo's page, outside Anvil -->
					<a class={phone.row(true)} href={i.forgejoUrl} target="_blank" rel="noreferrer"><span class="{phone.rowText} {phone.rowTitle}">Open in Forgejo</span></a>
				{/if}
			</section>

			<section bind:this={talk} class={section} aria-label="Activity">
				{@render head('Activity')}
				<PhoneActivity {view} />
			</section>
		</div>
		<!-- Always on screen, so what Anvil refused is said here too. -->
		<div class="flex-none border-t border-border bg-sidebar pt-2">
			{#if !sheetOpen}{@render refused(view.error)}{/if}
			<PhoneComposer label="Write a comment" bind:value={() => view.comment, view.typeComment} sending={view.commenting} onsend={comment} />
		</div>
	{:else}
		{@render refused(view.error)}
		{#if !view.error && !view.streamError}<p class="px-4 py-3 text-muted-foreground" role="status">Loading…</p>{/if}
	{/if}
</div>

<PhoneSheet title="Issue" flush bind:open={menu}>
	{#if issue}
		{@render refused(view.error || moves.error)}
		{#if issue.state}<PhoneRow one title="Edit title and text" icon="edit" onclick={edit} />{/if}
		<PhoneRow one title={view.copied ? 'Copied' : 'Copy as Markdown'} icon={view.copied ? 'check' : 'copy'} onclick={view.copyMarkdown} />
		{#if issue.state === 'open'}<PhoneRow one title="Mark in progress" icon="play" disabled={view.busy || moves.busy} onclick={press(() => choose(moves.move('in_progress')))} />{/if}
		{#if issue.state === 'open' || issue.state === 'in_progress'}
			<PhoneRow one title="Close…" icon="check" onclick={() => ask('closed')} />
			<PhoneRow one title="Park…" icon="clock" onclick={() => ask('parked')} />
		{:else if issue.state}
			<PhoneRow one title="Reopen" icon="refresh" disabled={view.busy || moves.busy} onclick={press(() => choose(moves.move('open')))} />
		{/if}
		{#if issue.archivedMs}<PhoneRow one title="Unarchive" icon="refresh" disabled={view.busy || moves.busy} onclick={press(() => choose(view.unarchive()))} />{:else}<PhoneRow one title="Archive" icon="archive" tone="danger" disabled={view.busy || moves.busy} onclick={press(() => choose(view.archive()))} />{/if}
	{/if}
</PhoneSheet>

<PhoneSheet title="Edit issue" flush bind:open={editing}>
	{#if draft}
		{@const { form } = draft}
		<form
			onsubmit={press(async () => (await form.save()) && endEdit())}
		>
			<PhoneTextField label="Title" autocomplete="off" bind:value={form.title} />
			<div class={phone.field(true)}>
				<label for="issue-text" class={phone.fieldLabel}>Text</label>
				<textarea id="issue-text" class="{phone.textarea} min-h-60" bind:value={form.body}></textarea>
			</div>
			{@render refused(form.error)}
			<div class="{phone.btns} px-4 pt-3">
				<button type="button" class={phone.btn()} onclick={endEdit}>Cancel</button>
				<button type="submit" class={phone.btn('primary')} disabled={!form.ready}>Save</button>
			</div>
		</form>
	{/if}
</PhoneSheet>

<PhoneSheet title={moves.pending === 'parked' ? 'Park issue' : 'Close issue'} flush bind:open={() => !!moves.pending, (on: boolean) => void (on || (moves.pending = ''))}>
	{#if moves.pending}
		{@const closes = moves.pending === 'closed'}
		<PhoneTextField label={closes ? 'Evidence' : 'Reason'} multiline placeholder={closes ? 'What fixed it, or the pull request’s url.' : 'Why it waits.'} bind:value={moves.note} />
		{@render refused(moves.error)}
		<div class="px-4 pt-3"><button type="button" class="{phone.btn('primary')} w-full" disabled={moves.busy || !moves.note.trim()} onclick={press(() => moves.move(moves.pending))}>{closes ? 'Close' : 'Park'}</button></div>
	{/if}
</PhoneSheet>

<PhoneSheet title={startWords} flush bind:open={view.choosing}>
	{#if !view.bug}<PhoneSelect label="How" bind:value={() => view.picks, (v: string) => (view.picks = v as 'setup' | 'oneshot')} options={[{ value: 'setup', label: 'As a goal' }, { value: 'oneshot', label: 'As a one-shot' }]} />{/if}
	<PhoneSelect label="Agent" bind:value={view.starter.choice} options={view.starter.choices} disabled={view.busy} />
	{#if view.mode === 'oneshot'}<PhoneSwitch label="Open the pull request at the start" bind:checked={view.openPr} />{/if}
	<p class="{quiet} px-4 pt-3">{view.mode === 'setup' ? 'An interview, facts and a plan, each for you to decide.' : 'One group, with no interview and no facts.'}</p>
	{@render refused(view.error)}
	<div class="px-4 pt-3"><button type="button" class="{phone.btn('primary')} w-full" disabled={view.busy} onclick={press(view.start)}>Start</button></div>
</PhoneSheet>

<PhoneSheet title="Link a pull request" flush bind:open={view.linking}>
	{#if view.linking}
		{@render refused(view.error)}
		{#each view.localPrs as p (p.url)}<div data-testid="local-pr-choice"><PhoneRow title="#{p.number} {p.title}" sub={p.head} disabled={view.busy || moves.busy} onclick={press(() => view.linkPr(p.url))} /></div>{/each}
		<form
			onsubmit={press(() => view.linkPr())}
		>
			<PhoneTextField label="Pull request url" type="url" inputmode="url" autocomplete="off" help="A pull request’s page on Forgejo. The issue closes when all its pull requests have merged." bind:value={view.prUrl} />
			<div class="px-4 pt-3"><button type="submit" class="{phone.btn('primary')} w-full" disabled={view.busy || !view.prUrl.trim()}>Link</button></div>
		</form>
	{/if}
</PhoneSheet>
