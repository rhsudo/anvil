<!-- What sits under one line of a phone's diff: its threads, and the reader's comments not sent yet. -->
<script lang="ts">
	import { phone } from '@anvil/design-system';
	import { at, comments, draftsAt, threadsAt, type Spot } from '#lib/comments.svelte.ts';
	import PhoneDraft from '#lib/PhoneDraft.svelte';
	import PostedToInbox from '#lib/PostedToInbox.svelte';
	import PhoneThread from '#lib/PhoneThread.svelte';

	let { spot }: { spot: Spot } = $props();
</script>

<div class="flex flex-col gap-2 px-3 py-2 whitespace-normal empty:hidden" data-testid="line-comments" data-spot={`${spot.side}:${spot.line}`}>
	{#each threadsAt(spot) as t (t.id)}<div class="{phone.card()} flex flex-col gap-2"><PhoneThread thread={t} /></div>{/each}
	{#each draftsAt(spot) as d (d.id)}<PhoneDraft draft={d} />{/each}
	{#if comments.posted && at(spot)(comments.posted)}<PostedToInbox link="inline-flex min-h-11 items-center" />{/if}
</div>
