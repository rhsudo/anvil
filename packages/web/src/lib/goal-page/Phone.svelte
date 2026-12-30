<!--
	One goal on a phone: the one thing it waits for with its button, then Progress (its groups, properties and stats) or
	Decisions (its record). A proposal is read and decided over the page, at an address of its own. What needs a choice or a
	text asks in a sheet. Its behaviour is state.svelte.ts's.
-->
<script lang="ts">
	import { resolve } from '$app/paths';
	import { page } from '$app/state';
	import { Icon, PhoneRow, PhoneSections, PhoneSelect, PhoneSheet, PhoneTextField, phone, press, toneText } from '@anvil/design-system';
	import { goalWords } from '#lib/board.ts';
	import { PRS } from '#lib/goalPrs.ts';
	import { STAGE_TONES, STAGE_WORDS } from '#lib/goalStages.ts';
	import HeldUp from '#lib/HeldUp.svelte';
	import { assistant, mode } from '#lib/mode.svelte.ts';
	import PhaseRow from '#lib/PhaseRow.svelte';
	import { localPr, prLabel } from '#lib/prLinks.ts';
	import PhoneProposal from '#lib/proposals/PhoneProposal.svelte';
	import { keyOf } from '#lib/proposals/drafts.svelte.ts';
	import QueueControls from '#lib/QueueControls.svelte';
	import TopBar from '#lib/shell/TopBar.svelte';
	import Stats from '#lib/Stats.svelte';
	import { StepTicks } from '#lib/steps.svelte.ts';
	import { folderName, kindLabel, openSession } from '#lib/terminals.svelte.ts';
	import Title from '#lib/Title.svelte';
	import { Mode } from '../../client/anvil/v1/settings_pb.ts';
	import PhoneDecisions from './PhoneDecisions.svelte';
	import PhoneGroup from './PhoneGroup.svelte';
	import { deciders } from './record.ts';
	import { goalLink, GROUP, prPage, type GoalPage } from './state.svelte.ts';

	let { view }: { view: GoalPage } = $props();

	const { got, g, busy, error, unread, wait, step, proposal, choosing, adding, ending, merged, openPrs } = $derived(view);
	const queueing = $derived(wait.kind === 'start' && view.queueable);
	const tab = $derived(page.url.searchParams.get('tab') === 'decisions' ? 'decisions' : 'progress');
	/** The proposal being read: this one only, so the next one asks first. */
	const reading = $derived(proposal && page.url.searchParams.get('card') === keyOf(proposal) ? proposal : undefined);
	const home = $derived(goalLink(view.id));
	const sections = $derived([
		{ id: 'progress', label: 'Progress', count: got?.groups.length, href: home },
		{ id: 'decisions', label: 'Decisions', count: (got?.stages.length ?? 0) + (got?.corrections.length ?? 0), href: `${home}&tab=decisions` }
	]);

	const copied = $derived(!!view.copied && view.copied === got?.markdown);
	let menu = $state(false);
	/** The open group was closed by a tap: none is. */
	let folded = $state(false);
	function toggle(n: number) {
		folded = !folded && view.pickedN === n;
		view.chosen = n;
	}

	/** The step a session stopped on, being checked. */
	let checking = $state(false);
	let checked = $state('');
	const ticks = new StepTicks(
		() => view.id,
		async () => {
			await view.ticked();
			checking = false;
			checked = '';
		}
	);
	const sheetOpen = $derived(menu || !!choosing || adding || ending || (checking && !!step));

	async function start() {
		// The goal's live session goes on with it: nothing to pick.
		if (g?.startsSession) view.choose('start');
		else await view.startGroup(view.next!.n);
	}
	async function answer() {
		if (wait.kind === 'step') checking = true;
		else if (wait.kind === 'start') await start();
		else if (wait.kind === 'session') openSession(wait.to!);
		else view.choose('continue');
	}
	const answerAt = $derived(
		wait.kind === 'card' && proposal
			? `${home}&card=${encodeURIComponent(keyOf(proposal))}`
			: wait.kind === 'thread'
				? `${resolve('/inbox')}?thread=${encodeURIComponent(wait.to!)}`
				: wait.kind === 'merge'
					? prPage(wait.to!)
					: ''
	);
	async function go() {
		if (await (choosing === 'start' ? view.startGroup(view.next!.n) : view.continueGoal())) view.choosing = '';
	}
	async function end() {
		if (await view.end()) view.toggleEnding();
	}

	const quiet = 'text-[14px] text-muted-foreground [overflow-wrap:anywhere]';
	const link = 'inline-flex min-h-11 min-w-11 items-center underline';
	const prName = (url: string) => `${localPr(url) ? 'Local PR' : 'PR'} ${prLabel(url)}`;
</script>

{#snippet refused(why = error)}
	{#if why}<p role="alert" class="px-4 py-2 text-[14px] text-[var(--ds-danger)] [overflow-wrap:anywhere]">{why}</p>{/if}
{/snippet}

{#snippet head(words: string)}<div class={phone.caption}><h2 class={phone.heading}>{words}</h2></div>{/snippet}

<Title page={g?.title ?? 'Goal'} />

{#if !assistant()}
	{#if mode.known}
		<div class="px-4 py-6 font-sans text-[15px]">
			<p class="font-[550]">{mode.current === Mode.PAIR ? 'Goals are hidden in Pair mode.' : 'Goals are hidden in Quiet mode.'}</p>
			<p class="mt-1 text-muted-foreground">They are kept, and show again in Assistant mode.</p>
		</div>
	{/if}
{:else if reading}
	<!-- `reading?.`: once it is decided, the bar's link is read once more before it goes. -->
	<TopBar sub={g?.title} back={home}>
		<a class={phone.iconBtn} href="{resolve('/local/terminal')}?id={encodeURIComponent(reading?.sessionId ?? '')}" aria-label="Open its session"><Icon name="terminal" size={22} /></a>
	</TopBar>
	<div class="h-full" data-testid="goal-card"><PhoneProposal id={reading?.sessionId ?? ''} proposal={reading} /></div>
{:else}
	<TopBar sub={g && folderName(g.cwd)}>
		<button type="button" class={phone.iconBtn} aria-label="Goal actions" aria-haspopup="dialog" disabled={!g} onclick={() => ((view.error = ''), (menu = true))}><Icon name="more" size={22} /></button>
	</TopBar>
	<div class="h-full overflow-y-auto pb-6 font-sans text-[15px] leading-[1.5]">
		{#if !sheetOpen}{@render refused(error || unread)}{/if}
		{#if got && g}
			<div class="grid grid-cols-[minmax(0,1fr)] gap-3 p-4">
				{#if view.issue}<a class="{link} -my-2 justify-self-start text-[14px] {view.issueKey ? 'font-mono' : ''}" href="{resolve('/local/issue')}?id={encodeURIComponent(view.issue.id)}">{view.issueKey || 'Its issue'}</a>{/if}
				<h2 class="text-[20px] leading-[1.3] font-[650] [overflow-wrap:anywhere]">{g.title}</h2>
				<div class={phone.card(wait.kind !== 'doing' && wait.kind !== 'end')} role="region" aria-label="What it waits for">
					<p class="text-[13px] text-muted-foreground">{wait.head}</p>
					<p class="mt-0.5 font-[550] [overflow-wrap:anywhere]" data-testid="goal-waits">{wait.words}</p>
					{#if wait.kind === 'start' && view.says}<p class="mt-1 {quiet}">{view.says}</p>{/if}
					<!-- Queueing is the usual next step, so Start comes second. -->
					{#if queueing}<div class="pt-2" role="group" aria-label="Queue"><QueueControls {view} phone /></div>{/if}
					{#if wait.act}
						<!-- eslint-disable-next-line svelte/no-navigation-without-resolve -- answerAt resolves the route -->
						{#if answerAt}<a class="{phone.btn('primary')} mt-3" href={answerAt}>{wait.act}</a>
						{:else}<button type="button" class="{phone.btn(wait.kind === 'end' || queueing ? 'default' : 'primary')} mt-3 w-full" disabled={busy} onclick={press(answer)}>{wait.act}{wait.kind === 'start' && !g.startsSession ? ` with ${kindLabel(view.liveCli)}` : ''}</button>{/if}
					{/if}
				</div>
				{#if got.waitingPrs.length}
					<p class={quiet} data-testid="goal-waiting-prs">Waiting for their merge, oldest first:
						<!-- eslint-disable-next-line svelte/no-navigation-without-resolve -- prPage resolves the route -->
						{#each got.waitingPrs as url (url)}<a class="{link} mr-3 text-foreground" href={prPage(url)}>{prName(url)}</a>{/each}</p>
				{/if}
				{#if g.phases.length}<PhaseRow phone phases={g.phases} />{/if}
			</div>
			<!-- A change of section keeps the focus (SvelteKit's `reset`, read from ancestors). -->
			<div data-sveltekit-reset="false"><PhoneSections label="Goal sections" {sections} current={tab} /></div>
			{#if tab === 'decisions'}
				<PhoneDecisions {view} />
			{:else}
				<ol aria-label="Groups">
					{#each got.groups as x (x.n)}
						{@const open = !folded && view.pickedN === x.n}
						<li>
							<button type="button" class={phone.row()} aria-expanded={open} aria-label="Group {x.n}: {x.title}" data-testid="group-row" onclick={() => toggle(x.n)}>
								<span class="{phone.dot()} {toneText(GROUP[x.state])}"></span>
								<span class={phone.rowText}>
									<span class={phone.rowTitle}><span class="font-mono text-[13px] font-normal text-muted-foreground">{x.n}</span> {x.title}</span>
									<span class={phone.rowSub}>{x.state.replaceAll('_', ' ')} · {x.steps.filter((st) => st.doneMs).length} of {x.steps.length} steps</span>
								</span>
								<Icon name="chevron-down" size={18} class="mt-1 flex-none text-muted-foreground {open ? 'rotate-180' : ''}" />
							</button>
							{#if open}<PhoneGroup {view} {x} />{/if}
						</li>
					{:else}
						<li class="px-4 py-3 {quiet}">Its groups come with its plan.</li>
					{/each}
				</ol>

				<section aria-label="Properties">
					{@render head('Properties')}
					<div class={phone.fields}>
						<div class={phone.row(true)}><span class={phone.rowText}>State</span><span class={phone.tag()} data-testid="goal-state">{goalWords(g.state)}</span></div>
						<PhoneRow title={g.issueTitle} sub={['Issue', view.issueKey].filter(Boolean).join(' · ')} href="{resolve('/local/issue')}?id={encodeURIComponent(g.issueId)}" />
						{#if view.setupSession}<PhoneRow one title="Open the {view.byRepository ? 'repository' : 'setup'} session" icon="terminal" onclick={() => openSession(view.setupSession!)} />{/if}
						{#if got.groups.length > 1}
							{#if view.canPickPrs}<PhoneSelect label="Pull requests" help="Applies from the next group not started." options={PRS.map((p) => ({ value: p.id, label: p.label }))} disabled={busy} value={String(g.prs)} onchange={view.setPrs} />
							{:else}<div class={phone.row(true)}><span class={phone.rowText}>Pull requests</span><span class={quiet}>{PRS.find((p) => p.id === String(g.prs))?.label}</span></div>{/if}
						{/if}
						{#if g.continuesId}<PhoneRow one title="Continues an earlier goal" href={goalLink(g.continuesId)} />{/if}
						{#if g.continuedById}<PhoneRow one title="Continued by a new goal" href={goalLink(g.continuedById)} />{/if}
						<div class={phone.row(true)}><span class="flex-none">Folder</span><span class="min-w-0 flex-1 text-right font-mono text-[13px] text-muted-foreground [overflow-wrap:anywhere]">{g.cwd}</span></div>
					</div>
				</section>
				{#if got.covers.length}
					<section aria-label="Also closes on merge" data-testid="covers">
						{@render head('Also closes on merge')}
						<div class={phone.fields}>{#each got.covers as c (c.id)}<PhoneRow title={c.title} sub={c.state.replaceAll('_', ' ')} href="{resolve('/local/issue')}?id={encodeURIComponent(c.id)}" />{/each}</div>
					</section>
				{/if}
				{#if got.stats?.timeline.length}<section aria-label="Stats"><Stats phone stats={got.stats} tones={view.statTones} words={view.statWords} /></section>{/if}
				{#if got.heldUp}<HeldUp phone heldUp={got.heldUp} />{/if}
				{#if got.setupStats?.timeline.length}
					<section class="px-4 pt-2" aria-label="Setup" data-testid="setup-stages">
						<h2 class={phone.heading}>Setup</h2>
						<Stats compact stats={got.setupStats} tones={STAGE_TONES} words={STAGE_WORDS} />
						{#each deciders(got, 0, ['interview', 'facts', 'plan']) as line (line)}<p class="mt-1 text-[13px] text-muted-foreground">{line}</p>{/each}
					</section>
				{/if}
			{/if}
		{:else if view.id && !unread}
			<p class="px-4 py-3 text-muted-foreground" role="status">Loading goal…</p>
		{/if}
	</div>

	<PhoneSheet title="Goal" flush bind:open={menu}>
		{@render refused()}
		{#if view.canFollowUp}<PhoneRow title="Follow-up" sub="A New issue session; its saved issue goes next in this repository's work queue" icon="plus" disabled={view.busy} onclick={press(async () => { if (await view.followUp()) menu = false; })} />{/if}
		<PhoneRow one title={copied ? 'Copied' : 'Copy as Markdown'} icon={copied ? 'check' : 'copy'} onclick={view.copyMarkdown} />
		{#if view.canEnd}<PhoneRow one title="End goal here…" icon="close" tone="danger" onclick={() => ((menu = false), (view.ending = true))} />{/if}
	</PhoneSheet>

	<PhoneSheet title={choosing === 'continue' ? 'Continue as new goal' : `${view.verb} goal`} flush bind:open={() => !!choosing, (on: boolean) => void (on || (view.choosing = ''))}>
		<PhoneSelect label="Agent" bind:value={view.agent} options={view.agents} disabled={busy} />
		{@render refused()}
		<div class="px-4 pt-3"><button type="button" class="{phone.btn('primary')} w-full" disabled={busy || (choosing === 'start' && !view.next)} onclick={press(go)}>{choosing === 'continue' ? 'Continue' : view.verb}</button></div>
	</PhoneSheet>

	<PhoneSheet title="Step {step?.stepId ?? ''}" flush bind:open={() => checking && !!step, (on: boolean) => (checking = on)}>
		{#if step}
			<div class="px-4 pb-3">
				<p class="font-[550] [overflow-wrap:anywhere]">{step.text}</p>
				<!-- eslint-disable-next-line svelte/no-at-html-tags -- rendered and sanitized on the server (anvil_core::markdown) -->
				<div class="anvil-markdown mt-2 [overflow-wrap:anywhere]" data-testid="step-ask">{@html step.askHtml}</div>
			</div>
			<PhoneTextField label="What you checked" help="Optional. It goes in the PR." multiline bind:value={checked} />
			{@render refused(ticks.error)}
			<div class="px-4 pt-3"><button type="button" class="{phone.btn('primary')} w-full" disabled={ticks.busy} onclick={press(() => ticks.tick(step.stepId, checked))}>Tick</button></div>
		{/if}
	</PhoneSheet>

	<!-- Closed by a stray tap, both keep what was typed. -->
	<PhoneSheet title="Add a correction" flush bind:open={view.adding}>
		<PhoneTextField label="Correction" placeholder="What the plan gets wrong, and what is right instead." multiline bind:value={view.correction} />
		<PhoneTextField label="The plan's wording it replaces" help="Optional." multiline bind:value={view.replaces} />
		{@render refused()}
		<div class="{phone.btns} px-4 pt-3">
			<button type="button" class={phone.btn()} onclick={view.dropCorrection}>Cancel</button>
			<button type="button" class={phone.btn('primary')} disabled={busy || !view.correction.trim()} onclick={press(() => view.addCorrection())}>Add</button>
		</div>
	</PhoneSheet>

	<PhoneSheet title="End goal here" flush bind:open={view.ending}>
		{#if merged.length || openPrs.length}
			<div class="grid gap-2 px-4 pb-3 text-[14px]" data-testid="end-keeps">
				{#if merged.length}
					<p>Merged already, and staying on the default branch:</p>
					<ul class="list-disc pl-5">{#each merged as x (x.n)}<li>Group {x.n}: {x.title}</li>{/each}</ul>
				{/if}
				{#if openPrs.length}
					<p>Still open, and staying open for you to merge or close:
						<!-- eslint-disable-next-line svelte/no-navigation-without-resolve -- prPage resolves the route -->
						{#each openPrs as url (url)}<a class="{link} mr-3" href={prPage(url)}>{prName(url)}</a>{/each}</p>
				{/if}
			</div>
		{/if}
		<PhoneTextField label="Why it ends here" multiline bind:value={view.reason} />
		{@render refused()}
		<div class="px-4 pt-3"><button type="button" class="{phone.btn('danger')} w-full" disabled={busy || !view.reason.trim()} onclick={press(end)}>End goal</button></div>
	</PhoneSheet>
{/if}
