<!--
	The Overview's briefing across all of Anvil (QueueService.BriefOverview): a header with the fold, the window it
	covered and its age, the window picker and one button (Generate, Regenerate, or Stop while it runs). While the agent
	runs the box shows its live log; then the readout the server rendered, Anvil's references linked to their pages.
	Only when asked (invariant 6). The server decides what is stored and why a run ended; the box only shows it.
-->
<script lang="ts">
	import { onMount } from 'svelte';
	import { goto } from '$app/navigation';
	import { resolve } from '$app/paths';
	import { btn, IconButton, PaneTitle, SelectField } from '@anvil/design-system';
	import { ConnectError } from '@connectrpc/connect';
	import { queue } from './api.ts';
	import AdapterHint from './AdapterHint.svelte';
	import PiLog from './PiLog.svelte';
	import { ai, aiOff, loadAi } from './ai.svelte.ts';
	import { BriefingWindow, type OverviewBriefing } from '../client/anvil/v1/queue_pb.ts';

	let { briefing }: { briefing: OverviewBriefing | undefined } = $props();

	const WINDOWS: { value: BriefingWindow; label: string; option: string }[] = [
		{ value: BriefingWindow.DAY, label: '24 hours', option: 'Last 24 hours' },
		{ value: BriefingWindow.THREE_DAYS, label: '3 days', option: 'Last 3 days' },
		{ value: BriefingWindow.WEEK, label: '7 days', option: 'Last 7 days' },
		{ value: BriefingWindow.SINCE_LAST, label: 'since last briefing', option: 'Since the last briefing' }
	];
	const options = WINDOWS.map((w) => ({ value: String(w.value), label: w.option }));

	const written = $derived(Number(briefing?.writtenMs ?? 0n));
	const has = $derived(written > 0);
	const running = $derived(!!briefing?.running);
	// The picker: the reader's pick on this page, else the window the server last ran.
	let picked = $state<string>();
	const choice = $derived(picked ?? String(briefing?.chosen || BriefingWindow.DAY));

	// Open by default; a fold is kept in the browser.
	const FOLD_KEY = 'anvil-overview-briefing';
	let open = $state(localStorage.getItem(FOLD_KEY) !== 'closed');
	function fold(to: boolean) {
		open = to;
		localStorage.setItem(FOLD_KEY, to ? 'open' : 'closed');
	}

	// "generated 3 days ago": the minute is enough.
	let nowMs = $state(Date.now());
	onMount(() => {
		void loadAi();
		const t = setInterval(() => (nowMs = Date.now()), 60_000);
		return () => clearInterval(t);
	});
	const rtf = new Intl.RelativeTimeFormat(undefined, { numeric: 'auto' });
	function ago(ms: number) {
		const min = Math.round(Math.max(0, ms) / 60_000);
		if (min < 60) return rtf.format(-min, 'minute');
		if (min < 48 * 60) return rtf.format(-Math.round(min / 60), 'hour');
		return rtf.format(-Math.round(min / (24 * 60)), 'day');
	}
	const covered = $derived(WINDOWS.find((w) => w.value === briefing?.window)?.label ?? '');
	// Stale once older than its own window (since-last included: its window is written − from).
	const stale = $derived(has && nowMs - written > written - Number(briefing?.fromMs ?? 0n));

	let error = $state('');
	async function call(f: () => Promise<unknown>) {
		try {
			await f();
			error = '';
		} catch (e) {
			error = ConnectError.from(e).rawMessage;
		}
	}
	const generate = () => call(() => queue.briefOverview({ window: Number(choice) as BriefingWindow }));
	const stop = () => call(() => queue.cancelOverviewBriefing({}));

	// The server links Anvil's references to app paths (in a new tab, as every rendered link): open them here instead.
	function inPlace(e: MouseEvent) {
		const a = (e.target as Element | null)?.closest('a');
		const href = a?.getAttribute('href') ?? '';
		if (!href.startsWith('/') || href.startsWith('//')) return;
		e.preventDefault();
		// eslint-disable-next-line svelte/no-navigation-without-resolve -- the server's app path, under the app's base
		void goto(`${resolve('/').replace(/\/$/, '')}${href}`);
	}
</script>

<div class="flex flex-col" data-testid="overview-briefing">
	<!-- 36px, as the Files and Diff titles, so the controls clear the title's lines. -->
	<div class="contents [&>*]:h-9">
		<PaneTitle title="Briefing">
			{#snippet lead()}
				{#if has}<IconButton icon={open ? 'chevron-down' : 'chevron-right'} label={open ? 'Fold briefing' : 'Open briefing'} onclick={() => fold(!open)} />{/if}
			{/snippet}
			{#if has}
				<span class="font-sans text-[length:var(--type-caption)] font-normal text-muted-foreground normal-case" data-testid="briefing-age"
					>{covered} · generated {ago(nowMs - written)}</span
				>
			{/if}
			{#if stale}<span class="rounded border border-[var(--ds-line)] px-1.5 font-sans text-[length:var(--type-caption)] font-normal text-[var(--ds-warning)] normal-case" data-testid="briefing-stale">Stale</span>{/if}
			{#if aiOff()}
				<AdapterHint text="Briefings are off: no model is set up." section="ai" caption={ai.unavailable} />
			{:else}
				<div class="w-44 font-normal normal-case">
					<SelectField ariaLabel="Briefing window" compact value={choice} {options} disabled={running} onchange={(v: string) => (picked = v)} />
				</div>
				{#if running}
					<button type="button" class={btn()} onclick={stop}>Stop</button>
				{:else}
					<button type="button" class={btn()} onclick={generate}>{has ? 'Regenerate' : 'Generate'}</button>
				{/if}
			{/if}
		</PaneTitle>
	</div>
	{#if error || briefing?.error}
		<p role="alert" class="m-0 px-3 py-1 text-[length:var(--type-caption)] text-[var(--ds-danger)]">{error || briefing?.error}</p>
	{/if}
	{#if running || (has && open)}
		<div class="flex h-[33vh] min-h-0 flex-col border-t border-[var(--ds-line)]" data-testid="briefing-panel">
			{#if running}
				{#if briefing?.chatId}{#key briefing.chatId}<PiLog chatId={briefing.chatId} prompt="Anvil's report" fill />{/key}{/if}
			{:else}
				<!-- The links inside take the keys; the click here only keeps theirs in this window. -->
				<!-- svelte-ignore a11y_click_events_have_key_events, a11y_no_static_element_interactions -->
				<div class="min-h-0 flex-1 overflow-y-auto px-3 py-2" data-testid="briefing-body" onclick={inPlace}>
					<!-- eslint-disable-next-line svelte/no-at-html-tags -- sanitized on the server (crates/core/src/markdown.rs) -->
					<div class="anvil-markdown">{@html briefing?.html ?? ''}</div>
					<p class="mt-2 mb-0 text-[length:var(--type-caption)] text-muted-foreground">Written by {briefing?.model}</p>
				</div>
			{/if}
		</div>
	{/if}
</div>
