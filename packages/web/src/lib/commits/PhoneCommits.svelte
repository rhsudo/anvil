<!--
	Commits on a phone: the list, each with whether it is read, or the open commit (PhoneCommit.svelte). Its behaviour is
	state.svelte.ts's.
-->
<script lang="ts">
	import { untrack } from 'svelte';
	import { PhoneRow, phone } from '@anvil/design-system';
	import { noun } from '#lib/comments.svelte.ts';
	import type { Tabbed } from '#lib/pr/tabs.svelte.ts';
	import { ago, short } from '#lib/pr/timeline.ts';
	import TopBar from '#lib/shell/TopBar.svelte';
	import Stats from '#lib/Stats.svelte';
	import PhoneCommit from './PhoneCommit.svelte';
	import { Commits } from './state.svelte.ts';

	let { view }: { view: Tabbed } = $props();

	const tab = new Commits(() => ({ prRef: view.prRef, updatedAt: view.updatedAt, selected: view.commit, paged: true }));
	const { list, stats, sha, detail } = $derived(tab);

	/** How far the list was scrolled when a commit opened. */
	let place = 0;
	const keepPlace = (el: HTMLElement) => untrack(() => void (el.scrollTop = place));
	const alert = 'text-[14px] text-[var(--ds-danger)] [overflow-wrap:anywhere]';
</script>

{#if sha && detail}
	{#key sha}<PhoneCommit commits={tab} {detail} />{/key}
{:else if sha}
	<TopBar sub="Commit {short(sha)}" back={tab.href()} />
	<div class="flex flex-col gap-3 p-4 font-sans text-[15px]">
		{#if tab.error}
			<p role="alert" class={alert}>{tab.error}</p>
			<button type="button" class={phone.btn()} onclick={tab.retry}>Retry</button>
		{:else}
			<p role="status" class="text-muted-foreground">Loading this commit…</p>
		{/if}
	</div>
{:else}
	<div class="min-h-0 flex-1 overflow-y-auto pb-4 font-sans text-[15px] leading-[1.5]" data-testid="commits" {@attach keepPlace} onscroll={(event) => (place = event.currentTarget.scrollTop)}>
		{#if stats?.timeline.length}
			<div class="border-b border-border"><Stats {stats} phone tones={{ working: 'info', idle: 'muted' }} words={{ working: 'Working', idle: 'Since last commit' }} /></div>
		{/if}
		{#if tab.listError}<p role="alert" class="p-4 {alert}">{tab.listError}</p>{/if}
		{#each list as c (c.sha)}
			{@const unread = tab.unread(c)}
			<PhoneRow href={tab.href(c.sha)} title={c.subject} dot={unread ? 'info' : 'muted'} sub="{unread ? 'Not read yet' : 'Read'} · {c.author} · {short(c.sha)} · {ago(c.authoredAt)}" />
		{:else}
			{#if !tab.listError}<p class="p-4 text-muted-foreground" role="status">{list ? `No commits in this ${noun()}.` : 'Loading commits…'}</p>{/if}
		{/each}
	</div>
{/if}
