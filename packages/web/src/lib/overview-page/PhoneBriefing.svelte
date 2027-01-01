<script lang="ts">
	// The Overview's briefing on a phone: what it covered and its age, the time to cover, writing or stopping it, its live
	// log, then its text. Its behaviour is briefing.svelte.ts's.
	import { resolve } from '$app/paths';
	import { Icon, PhoneRow, PhoneSelect, phone, press } from '@anvil/design-system';
	import { ai, aiOff } from '#lib/ai.svelte.ts';
	import PiLog from '#lib/PiLog.svelte';
	import type { Briefing } from './briefing.svelte.ts';

	let { briefing }: { briefing: Briefing } = $props();
</script>

<section aria-label="Briefing" data-testid="overview-briefing">
	<div class={phone.caption}><h2 class={phone.heading}>Briefing</h2></div>
	<div class="border-t border-border">
		{#if briefing.has}
			<button type="button" class={phone.row(true)} aria-expanded={briefing.open} onclick={() => briefing.fold(!briefing.open)}>
				<span class="{phone.rowText} text-[14px]" data-testid="briefing-age">{briefing.age}</span>
				{#if briefing.stale}<span class={phone.tag('warn')} data-testid="briefing-stale">Stale</span>{/if}
				<Icon name={briefing.open ? 'chevron-down' : 'chevron-right'} size={16} />
			</button>
		{/if}
		{#if briefing.error}<p role="alert" class="px-4 py-2 font-sans text-[14px] text-[var(--ds-danger)] [overflow-wrap:anywhere]">{briefing.error}</p>{/if}
		{#if briefing.running}
			<div class="flex h-[40vh] min-h-0 flex-col border-b border-border" data-testid="briefing-panel">
				{#if briefing.now?.chatId}{#key briefing.now.chatId}<PiLog chatId={briefing.now.chatId} prompt="Anvil's report" fill />{/key}{:else}<p role="status" class="p-4 font-sans text-[14px] text-muted-foreground">Writing the briefing…</p>{/if}
			</div>
		{:else if briefing.has && briefing.open}
			<!-- The links inside take the keys; the click here only keeps theirs in this window. -->
			<!-- svelte-ignore a11y_click_events_have_key_events, a11y_no_static_element_interactions -->
			<div class="border-b border-border px-4 py-3 font-sans text-[15px]" data-testid="briefing-body" onclick={briefing.inPlace}>
				<!-- eslint-disable-next-line svelte/no-at-html-tags -- sanitized on the server (crates/core/src/markdown.rs) -->
				<div class="anvil-markdown [overflow-wrap:anywhere]">{@html briefing.now?.html ?? ''}</div>
				<p class="mt-2 text-[13px] text-muted-foreground">Written by {briefing.now?.model}</p>
			</div>
		{/if}
		{#if aiOff()}
			<PhoneRow title="Briefings are off: no model is set up" sub="{ai.unavailable} Set one up in Settings." icon="info" href="{resolve('/settings')}?section=ai" />
		{:else}
			<PhoneSelect label="Time it covers" value={briefing.choice} options={briefing.options} disabled={briefing.running} onchange={(v: string) => (briefing.picked = v)} />
			<div class="px-4 pt-3">
				{#if briefing.running}
					<button type="button" class="{phone.btn()} w-full" onclick={press(briefing.stop)}>Stop</button>
				{:else}
					<button type="button" class="{phone.btn()} w-full" onclick={press(briefing.generate)}>{briefing.has ? 'Write again' : 'Write a briefing'}</button>
				{/if}
			</div>
		{/if}
	</div>
</section>
