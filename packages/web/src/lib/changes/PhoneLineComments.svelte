<!-- What sits under one line of a phone's diff: its threads, and the reader's comments not sent yet. To read only. -->
<script lang="ts">
	import { phone } from '@anvil/design-system';
	import { draftsAt, repliesTo, threadsAt, type Spot } from '#lib/comments.svelte.ts';
	import PhoneThread from '#lib/PhoneThread.svelte';
	import type { ReviewDraft } from '../../client/anvil/v1/pr_pb.ts';

	let { spot }: { spot: Spot } = $props();
</script>

{#snippet unsent(d: ReviewDraft)}
	<p class="text-[13px] text-muted-foreground">You · not sent yet</p>
	<p class="whitespace-pre-wrap [overflow-wrap:anywhere]">{d.body}</p>
{/snippet}

<div class="flex flex-col gap-2 px-3 py-2 whitespace-normal empty:hidden" data-testid="line-comments" data-spot={`${spot.side}:${spot.line}`}>
	{#each threadsAt(spot) as t (t.id)}
		<div class="{phone.card()} flex flex-col gap-2">
			<PhoneThread thread={t} />
			{#each repliesTo(t.id) as d (d.id)}{@render unsent(d)}{/each}
		</div>
	{/each}
	{#each draftsAt(spot) as d (d.id)}<div class="{phone.card()} border-dashed">{@render unsent(d)}</div>{/each}
</div>
