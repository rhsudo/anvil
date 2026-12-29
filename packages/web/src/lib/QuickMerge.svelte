<script lang="ts">
	// The Overview's quick Merge on a Ready row, on a computer: its behaviour is pr/quickMerge.svelte.ts's.
	import { Button, Sheet } from '@anvil/design-system';
	import MergeSheet from '#lib/MergeSheet.svelte';
	import { QuickMerge } from '#lib/pr/quickMerge.svelte.ts';
	import type { PullRequest } from '../client/anvil/v1/queue_pb.ts';

	let { member }: { member: PullRequest } = $props();
	const quick = new QuickMerge(() => member);
</script>

<div class="shrink-0">
	<Button onclick={quick.start}>Merge</Button>
	<MergeSheet form={quick.form} />
	<Sheet bind:open={quick.noting} title="Merge" label="Merge #{member.number}">
		<p role="status" class="m-0 font-sans text-[12px]">{quick.note}</p>
		{#snippet footer()}<Button onclick={() => (quick.noting = false)}>Close</Button>{/snippet}
	</Sheet>
</div>
