<!--
	The phone's frame around a page: the top bar, Work's sections and the five tabs. Off (`on` false: the desktop's layout),
	it draws nothing of its own. The page is drawn in one place either way, so it stays mounted when the window's size
	changes, with what was typed in it. A page without a phone layout (pages.ts) says so instead, and opens its desktop
	version here when asked; it isn't drawn before, but one already open stays, hidden behind the note.
-->
<script lang="ts">
	import type { Snippet } from 'svelte';
	import { resolve } from '$app/paths';
	import { page } from '$app/state';
	import { EmptyState, Icon, PhoneSections, PhoneTabBar, PhoneTopBar, phone } from '@anvil/design-system';
	import { assistant } from '#lib/mode.svelte.ts';
	import { tabs as openTabs } from '#lib/tabs.svelte.ts';
	import Title from '#lib/Title.svelte';
	import { pageTitle } from '#lib/title.svelte.ts';
	import RunningAi from './RunningAi.svelte';
	import { phonePage, TABS, type PhonePage } from './pages.ts';
	import { inboxWaiting } from './state.svelte.ts';
	import { topBar } from './topBar.svelte.ts';

	let { on, banners, children }: { on: boolean; banners: Snippet; children: Snippet } = $props();

	// No page at this address: the error page, opened from nowhere.
	const here: PhonePage = $derived(page.route.id ? phonePage(page.route.id, page.url.searchParams) : { tab: 'inbox', name: 'Anvil', layout: 'ready' });
	const path = $derived(page.url.pathname);
	/** The page as Back leaves it: in the Inbox and the Sessions tab, what is open is one. */
	const place = $derived(here.back ? path + page.url.search : path);
	/** The place whose desktop version was opened, until it is left. */
	let opened = $state('');
	/** The page that is drawn, shown or not, until it is left. */
	let kept = $state('');
	$effect.pre(() => {
		if (opened !== place) opened = '';
		kept = !on || here.layout === 'ready' || opened === place || kept === path ? path : '';
	});
	const desktop = $derived(on && opened === place);
	const note = $derived(on && here.layout.startsWith('ANVIL-') && !desktop);
	const drawn = $derived(!note || kept === path);
	const root = $derived(here.root);
	// Goals are AI work: Pair and Quiet modes leave them out, as the desktop's sidebar does.
	const sections = $derived([
		{ id: '/issues', label: 'Issues', href: '/issues' },
		...(assistant() ? [{ id: '/goals', label: 'Goals', href: '/goals' }] : []),
		{ id: '/work', label: 'Queue', href: '/work' }
	]);
	/** Work's section used last, kept in the browser. */
	const SECTION = 'anvil.phone.work';
	let last = $state(localStorage.getItem(SECTION));
	$effect(() => {
		const id = page.route.id;
		if (on && sections.some((s) => s.id === id)) localStorage.setItem(SECTION, (last = id!));
	});
	// One the mode hides is not opened: Issues is.
	const work = $derived((sections.find((s) => s.id === last) ?? sections[0]).href);
	const tabs = $derived(TABS.map((t) => (t.id === 'inbox' ? { ...t, count: inboxWaiting() } : t.id === 'work' ? { ...t, href: work } : t)));
	/** The page this one was opened from, as the desktop's back links know it, else the tab's own. */
	const back = $derived(here.back ?? openTabs.list.find((t) => t.id === openTabs.active)?.trail?.at(-1)?.url ?? tabs.find((t) => t.id === here.tab)?.href);
</script>

<!-- A page's own foot leaves room for the home bar, and so do the tabs: a page with neither gets it here. -->
<div class="min-h-0 min-w-0 {on ? `flex flex-col ${!root && (note || desktop) ? 'pb-[env(safe-area-inset-bottom)]' : ''}` : 'grid grid-cols-[minmax(0,1fr)] grid-rows-[auto_minmax(0,1fr)]'}">
	{#if on}
		<PhoneTopBar
			title={here.root ? here.name : pageTitle.now || here.name}
			sub={topBar.now.sub}
			back={root ? undefined : (topBar.now.back ?? back)}
		>
			{#snippet actions()}<RunningAi />{@render topBar.now.actions?.()}{#if root && here.tab === 'work'}<a class={phone.iconBtn} href={resolve('/new-issue')} aria-label="New issue"><Icon name="plus" size={22} /></a>{/if}{/snippet}
		</PhoneTopBar>
		{#if root && here.tab === 'work'}<PhoneSections {sections} current={page.route.id ?? ''} />{/if}
	{/if}
	{@render banners()}
	{#if note}
		<div class="min-h-0 flex-1 overflow-y-auto p-4" data-testid="no-phone-layout">
			{#if !drawn}<Title page={here.name} />{/if}
			<EmptyState title="This page has no phone layout yet" text="Its desktop version works here: scroll and zoom to get around.">
				<button type="button" class={phone.btn('primary')} onclick={() => (opened = place)}>Open the desktop version</button>
			</EmptyState>
		</div>
	{/if}
	<!-- The desktop version gets the smallest window the app allows (crates/desktop/tauri.conf.json). -->
	<div class={!on ? 'contents' : note ? 'hidden' : `min-h-0 flex-1 ${desktop ? 'overflow-auto' : ''}`}>
		<div class={on ? `relative grid h-full grid-cols-[minmax(0,1fr)] grid-rows-[minmax(0,1fr)] ${desktop ? 'min-h-[620px] min-w-[980px]' : ''}` : 'contents'}>
			{#if drawn}{@render children()}{/if}
		</div>
	</div>
	{#if on && root}<PhoneTabBar {tabs} current={here.tab} />{/if}
</div>
