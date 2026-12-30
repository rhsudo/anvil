<!--
	The work queue on the issue's page and on its goal's, in both layouts: its place there with a way out, or Queue and Queue
	next, or why it can't be queued yet. `notes` go above the buttons and `children` beside them: what only that page has.
-->
<script lang="ts">
	import { resolve } from '$app/paths';
	import { btn, phone as ph, press } from '@anvil/design-system';
	import type { Snippet } from 'svelte';
	import { assistant } from './mode.svelte.ts';
	import type { Queueing } from './queuePlace.svelte.ts';

	let { view, phone = false, notes, children }: { view: Queueing; phone?: boolean; notes?: Snippet; children?: Snippet } = $props();

	const { marked, approved, busy } = $derived(view);
	const { place, item, lost } = $derived(view.queue);
	const where = $derived(place === 0 ? 'Running from the work queue' : `Queued: ${place === 1 ? 'next' : `number ${place}`} in its repository`);
	const quiet = $derived(phone ? 'text-[14px] text-muted-foreground [overflow-wrap:anywhere]' : 'm-0 text-[length:var(--type-control)] text-muted-foreground');
	const main = $derived(phone ? ph.btn('primary') : btn('primary'));
	const other = $derived(phone ? ph.btn() : btn('ghost'));
</script>

<div class="flex flex-col {phone ? 'gap-1' : 'gap-2.5'}">
	{#if place >= 0}<a data-testid="queued" class={phone ? 'inline-flex min-h-11 min-w-11 items-center self-start underline' : `${quiet} self-start underline hover:text-foreground`} href={resolve('/work')}>{where}{item?.oneShot && assistant() ? ', as a one-shot' : ''}</a>{/if}
	{#if lost}<p role="status" class={quiet}>Reconnecting to the work queue: {lost}</p>{/if}
	{@render notes?.()}
	{#if !marked && place < 0}<p class={quiet} data-testid="queue-not-ready">It isn't marked ready for work, so it can't be queued.</p>{/if}
	<div class="flex flex-wrap items-center {phone ? 'gap-2.5 pt-2' : 'gap-1.5'}">
		{#if !marked}<button type="button" class={main} disabled={busy} onclick={press(() => view.markReady(true))}>Mark ready for work</button>{/if}
		<!-- An approved goal runs as it is when its turn comes. -->
		{#if marked && approved && place < 0}
			<button type="button" class={main} disabled={busy} onclick={press(() => view.enqueue(false))}>Queue</button>
			<button type="button" class={other} disabled={busy} onclick={press(() => view.enqueue(true))}>Queue next</button>
		{/if}
		{#if place > 0}<button type="button" class={other} disabled={busy} onclick={press(view.takeOut)}>Take out of the queue</button>{/if}
		{@render children?.()}
	</div>
</div>
