<!--
	Briefings on the queue: Brief all (only when asked; it briefs what is missing or out of date, and shows only while
	there is some), its progress and Cancel, and the briefing chips (each sets the Briefing filter).
	Briefings are plain text: model output is never rendered as Markdown.
-->
<script lang="ts">
	import { btn, press } from '@anvil/design-system';
	import AdapterHint from './AdapterHint.svelte';
	import type { ReviewList } from './review-list/state.svelte.ts';

	let { list }: { list: ReviewList } = $props();

	const b = $derived(list.briefings);
	const error = $derived(list.briefingError || b?.error);
	const chip =
		'rounded-full border px-2 py-0.5 text-[length:var(--type-caption)] text-muted-foreground hover:bg-accent aria-pressed:bg-accent aria-pressed:font-medium aria-pressed:text-foreground';
</script>

{#if list.briefingShows}
<section aria-label="Briefings" class="flex flex-col gap-2" data-testid="briefings">
	<div class="flex flex-wrap items-center gap-2">
		{#if list.briefingRun}
			<span role="status" class="text-[length:var(--type-control)] text-muted-foreground">{list.briefingRun}</span>
			<button type="button" class={btn('ghost')} onclick={press(list.cancelBriefing)}>Cancel</button>
		{:else if list.briefingsOff}
			<AdapterHint text="Briefings are off: no model is set up." section="ai" caption={list.briefingsOff} />
		{:else if b?.toBrief}
			<button type="button" class={btn('primary')} onclick={press(list.briefAll)}>Brief {b.toBrief} PR{b.toBrief === 1 ? '' : 's'}</button>
		{/if}
		<div role="group" aria-label="Briefing" class="flex flex-wrap gap-1">
			{#each list.briefingChips as c (c.value)}
				<button type="button" class={chip} aria-pressed={c.on} onclick={() => list.edit({ briefing: c.value })}>{c.label}</button>
			{/each}
		</div>
	</div>
	{#if error}<p role="alert" class="text-[length:var(--type-caption)] text-[var(--ds-danger)]">{error}</p>{/if}
</section>
{/if}
