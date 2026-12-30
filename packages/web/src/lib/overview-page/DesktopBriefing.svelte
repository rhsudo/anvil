<!--
	The Overview's briefing across all of Anvil (QueueService.BriefOverview): a header with the fold, the window it
	covered and its age, the window picker and one button (Generate, Regenerate, or Stop while it runs). While the agent
	runs the box shows its live log; then the readout the server rendered, Anvil's references linked to their pages.
	Its behaviour is briefing.svelte.ts's.
-->
<script lang="ts">
	import { btn, IconButton, PaneTitle, press, SelectField } from '@anvil/design-system';
	import AdapterHint from '#lib/AdapterHint.svelte';
	import { ai, aiOff } from '#lib/ai.svelte.ts';
	import PiLog from '#lib/PiLog.svelte';
	import type { Briefing } from './briefing.svelte.ts';

	let { briefing }: { briefing: Briefing } = $props();
</script>

<div class="flex flex-col" data-testid="overview-briefing">
	<!-- 36px, as the Files and Diff titles, so the controls clear the title's lines. -->
	<div class="contents [&>*]:h-9">
		<PaneTitle title="Briefing">
			{#snippet lead()}
				{#if briefing.has}<IconButton icon={briefing.open ? 'chevron-down' : 'chevron-right'} label={briefing.open ? 'Fold briefing' : 'Open briefing'} onclick={() => briefing.fold(!briefing.open)} />{/if}
			{/snippet}
			{#if briefing.has}
				<span class="font-sans text-[length:var(--type-caption)] font-normal text-muted-foreground normal-case" data-testid="briefing-age"
					>{briefing.age}</span
				>
			{/if}
			{#if briefing.stale}<span class="rounded border border-[var(--ds-line)] px-1.5 font-sans text-[length:var(--type-caption)] font-normal text-[var(--ds-warning)] normal-case" data-testid="briefing-stale">Stale</span>{/if}
			{#if aiOff()}
				<AdapterHint text="Briefings are off: no model is set up." section="ai" caption={ai.unavailable} />
			{:else}
				<div class="w-44 font-normal normal-case">
					<SelectField ariaLabel="Briefing window" compact value={briefing.choice} options={briefing.options} disabled={briefing.running} onchange={(v: string) => (briefing.picked = v)} />
				</div>
				{#if briefing.running}
					<button type="button" class={btn()} onclick={press(briefing.stop)}>Stop</button>
				{:else}
					<button type="button" class={btn()} onclick={press(briefing.generate)}>{briefing.has ? 'Regenerate' : 'Generate'}</button>
				{/if}
			{/if}
		</PaneTitle>
	</div>
	{#if briefing.error}
		<p role="alert" class="m-0 px-3 py-1 text-[length:var(--type-caption)] text-[var(--ds-danger)]">{briefing.error}</p>
	{/if}
	{#if briefing.running || (briefing.has && briefing.open)}
		<div class="flex h-[33vh] min-h-0 flex-col border-t border-[var(--ds-line)]" data-testid="briefing-panel">
			{#if briefing.running}
				{#if briefing.now?.chatId}{#key briefing.now.chatId}<PiLog chatId={briefing.now.chatId} prompt="Anvil's report" fill />{/key}{/if}
			{:else}
				<!-- The links inside take the keys; the click here only keeps theirs in this window. -->
				<!-- svelte-ignore a11y_click_events_have_key_events, a11y_no_static_element_interactions -->
				<div class="min-h-0 flex-1 overflow-y-auto px-3 py-2" data-testid="briefing-body" onclick={briefing.inPlace}>
					<!-- eslint-disable-next-line svelte/no-at-html-tags -- sanitized on the server (crates/core/src/markdown.rs) -->
					<div class="anvil-markdown">{@html briefing.now?.html ?? ''}</div>
					<p class="mt-2 mb-0 text-[length:var(--type-caption)] text-muted-foreground">Written by {briefing.now?.model}</p>
				</div>
			{/if}
		</div>
	{/if}
</div>
