<!-- The phone's Sessions tab: every session with its state, those that want you first, then the running and the ended ones.
     Each opens its own page and has a menu; New session, Stop all and Dismiss ended are the tab's own.
     Pair (`?pair=<repository>`) and web search (`?search`) open in its place; a computer's window shows the console's panes. -->
<script lang="ts">
	import { goto } from '$app/navigation';
	import { resolve } from '$app/paths';
	import { page } from '$app/state';
	import { Icon, PhoneRow, PhoneSheet, phone, press, type Tone } from '@anvil/design-system';
	import Title from '#lib/Title.svelte';
	import { keepsTab, stateLabel } from '#lib/consoleLayout.ts';
	import { waiting } from '#lib/issues.svelte.ts';
	import { assistant, pairAvailable } from '#lib/mode.svelte.ts';
	import { phoneWindow } from '#lib/phone.svelte.ts';
	import PhonePair from '#lib/PhonePair.svelte';
	import PhoneSearch from '#lib/PhoneSearch.svelte';
	import { openInSessions } from '#lib/shell/pages.ts';
	import TopBar from '#lib/shell/TopBar.svelte';
	import { actionsOf } from '#lib/terminal/actions.ts';
	import { SessionList } from '#lib/terminal/list.svelte.ts';
	import PhoneNewSession from '#lib/terminal/PhoneNewSession.svelte';
	import { dismissable, purposeOf, sessionName, sessionPlace, sessions } from '#lib/terminals.svelte.ts';
	import type { TerminalSession } from '../../client/anvil/v1/terminal_pb.ts';

	const open = $derived(openInSessions(page.url.searchParams));
	const repo = $derived(page.url.searchParams.get('pair') ?? '');

	const openAsk = (what: 'pair' | 'search') => {
		menu = false;
		// eslint-disable-next-line svelte/no-navigation-without-resolve -- the route is resolved; only the query differs
		void goto(`${resolve('/sessions')}?${what}`);
	};

	const does = new SessionList();
	const wants = (s: TerminalSession) => waiting(s.id) || (s.attention && keepsTab(s));
	// Pair and Quiet modes: shells only, as in the desktop's console.
	const list = $derived(sessions.list.filter((s) => assistant() || s.kind === 'shell'));
	const ended = $derived(list.filter(dismissable));
	const dismissEnded = $derived(`Dismiss ended (${ended.length})`);
	/** What Stop all stops: a session with a purpose keeps running. */
	const stops = $derived(list.filter((s) => s.running && !s.state));
	const groups = $derived(
		[
			{ name: 'Wants you', list: list.filter(wants) },
			{ name: 'Running', list: list.filter((s) => !wants(s) && keepsTab(s)) },
			{ name: 'Ended', list: list.filter((s) => !wants(s) && !keepsTab(s)) }
		].filter((g) => g.list.length)
	);

	let menu = $state(false);
	let adding = $state(false);
	let asking = $state(false);
	/** The session whose own menu is open. */
	let picked = $state('');
	const one = $derived(list.find((s) => s.id === picked));
	const can = $derived(one && actionsOf(one));

	function stateOf(s: TerminalSession): { word: string; tone: Tone } {
		if (wants(s)) return { word: 'wants you', tone: 'warn' };
		if (s.state && s.state !== 'running') return { word: stateLabel(s), tone: s.state === 'crashing' ? 'warn' : 'muted' };
		return s.running ? { word: 'running', tone: 'ok' } : { word: `ended${s.exitCode ? ` (exit ${s.exitCode})` : ''}`, tone: 'muted' };
	}
	/** Its state, what it is for, and where it runs when its name doesn't say. */
	const about = (s: TerminalSession, state: string) =>
		[state, s.purpose && purposeOf(s), s.title && sessionPlace(s), s.folderGone && 'folder gone', s.heldSinceMs && "Anvil's messages wait"].filter(Boolean).join(' · ');
	const link = (s: TerminalSession) => `${resolve('/local/terminal')}?id=${encodeURIComponent(s.id)}`;

	/** Runs a menu's action, which reads the session the menu is for; once it is done, the menus close. */
	async function run(call: () => Promise<unknown>) {
		await call();
		menu = asking = false;
		picked = '';
	}
</script>

{#if open === 'pair'}
	<Title page="Pair" />
	{#key repo}
		{#if phoneWindow() || !repo}
			<PhonePair {repo} />
		{:else}
			<!-- Loaded only here: its editor is a computer's. -->
			{#await import('#lib/PairPane.svelte') then { default: PairPane }}<div class="flex h-full min-h-0 flex-col"><PairPane {repo} /></div>{/await}
		{/if}
	{/key}
{:else if open === 'search'}
	<Title page="Search the web" />
	{#if phoneWindow()}
		<PhoneSearch />
	{:else}
		{#await import('#lib/SearchPane.svelte') then { default: SearchPane }}<div class="flex h-full min-h-0 flex-col"><SearchPane /></div>{/await}
	{/if}
{:else}
	<Title page="Sessions" />
	<TopBar>
		<button type="button" class={phone.iconBtn} aria-label="New session" onclick={() => (adding = true)}><Icon name="plus" size={22} /></button>
		<button type="button" class={phone.iconBtn} aria-label="Sessions menu" onclick={() => (menu = true)}><Icon name="more" size={22} /></button>
	</TopBar>

	<div class="h-full overflow-y-auto">
		{#if sessions.problem}
			<div role="alert" class="flex items-center gap-3 border-b border-border px-4 py-3 font-sans text-[14px] text-[var(--ds-warning)]">
				<p class="min-w-0 flex-1">{sessions.problem}</p>
				<button type="button" class={phone.btn('default', true)} disabled={does.busy} onclick={press(does.restartHelper)}>Restart helper</button>
			</div>
		{/if}
		{#if does.error}<p role="alert" class="border-b border-border px-4 py-3 font-sans text-[14px] text-[var(--ds-danger)]">{does.error}</p>{/if}
		{#each groups as g (g.name)}
			<section aria-label={g.name}>
				<div class="{phone.caption} items-center">
					<h2 class={phone.heading}>{g.name}</h2>
					{#if g.name === 'Ended' && ended.length}<button type="button" class={phone.btn('default', true)} disabled={does.busy} onclick={press(() => run(() => does.dismissAll(ended)))}>{dismissEnded}</button>{/if}
				</div>
				{#each g.list as s (s.id)}
					{@const state = stateOf(s)}
					<div class="flex">
						<div class="min-w-0 flex-1"><PhoneRow title={sessionName(s)} sub={about(s, state.word)} dot={state.tone} href={link(s)} /></div>
						<div class="flex flex-none items-center border-b border-border pr-1.5">
							<button type="button" class={phone.iconBtn} aria-label="Menu of {sessionName(s)}" onclick={() => (picked = s.id)}><Icon name="more" size={20} class="text-muted-foreground" /></button>
						</div>
					</div>
				{/each}
			</section>
		{:else}
			{#if sessions.loaded}
				<div class="flex flex-col items-center gap-4 px-4 py-8">
					<p class={phone.heading}>No sessions yet.</p>
					<button type="button" class={phone.btn('primary')} onclick={() => (adding = true)}>Start a session</button>
				</div>
			{/if}
		{/each}
		<section aria-label="Ask">
			<div class={phone.caption}><h2 class={phone.heading}>Ask</h2></div>
			{#if pairAvailable()}<PhoneRow icon="chat" title="Pair" sub="Ask about your code. It reads, and never changes anything." href="{resolve('/sessions')}?pair" />{/if}
			<PhoneRow icon="search" title="Search the web" sub="Links from several search engines" href="{resolve('/sessions')}?search" />
		</section>
	</div>

	<PhoneNewSession bind:open={adding} />
	<PhoneSheet title="Sessions" flush bind:open={menu}>
		<PhoneRow one title="New session" onclick={() => ((menu = false), (adding = true))} />
		<!-- Here too: a long list puts Ask far down. -->
		{#if pairAvailable()}<PhoneRow one title="Pair" onclick={() => openAsk('pair')} />{/if}
		<PhoneRow one title="Search the web" onclick={() => openAsk('search')} />
		{#if ended.length}<PhoneRow one title={dismissEnded} disabled={does.busy} onclick={press(() => run(() => does.dismissAll(ended)))} />{/if}
		{#if stops.length}<PhoneRow one title="Stop all…" tone="danger" onclick={() => ((menu = false), (asking = true))} />{/if}
	</PhoneSheet>
	<PhoneSheet title={one ? sessionName(one) : ''} flush bind:open={() => !!one, () => (picked = '')}>
		{#if one}
			<PhoneRow one title="Open" href={link(one)} />
			{#if can?.pause}<PhoneRow one title="Pause" disabled={does.busy} onclick={press(() => run(() => does.act(can.pause!)))} />{/if}
			{#if can?.resume || one.resumable}<PhoneRow one title="Resume" disabled={does.busy} onclick={press(() => run(() => does.resume(one)))} />{/if}
			{#if can?.stop}<PhoneRow one title="Stop" tone="danger" disabled={does.busy} onclick={press(() => run(() => does.act(can.stop!)))} />{/if}
			{#if dismissable(one)}<PhoneRow one title="Dismiss" sub="Takes it off the list, with its last screen" disabled={does.busy} onclick={press(() => run(() => does.dismiss(one)))} />{/if}
		{/if}
	</PhoneSheet>
	<PhoneSheet title="Stop all sessions?" bind:open={asking}>
		<div class="flex flex-col gap-3">
			<p>This ends {stops.length === 1 ? 'the session' : `the ${stops.length} sessions`} you started yourself. Those with a job from Anvil keep running: an issue, a goal, a review, a plan council or a repository.</p>
			<div class={phone.btns}>
				<button type="button" class={phone.btn()} onclick={() => (asking = false)}>Keep them</button>
				<button type="button" class={phone.btn('danger')} disabled={does.busy} onclick={press(() => run(does.stopAll))}>Stop all</button>
			</div>
		</div>
	</PhoneSheet>
{/if}
