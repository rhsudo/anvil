<script lang="ts">
	// The Overview's quick Merge on a phone: its behaviour is pr/quickMerge.svelte.ts's.
	import { PhoneSheet, phone } from '@anvil/design-system';
	import PhoneMergeSheet from '#lib/pr/PhoneMergeSheet.svelte';
	import { QuickMerge } from '#lib/pr/quickMerge.svelte.ts';
	import type { PullRequest } from '../../client/anvil/v1/queue_pb.ts';

	let { member }: { member: PullRequest } = $props();
	const quick = new QuickMerge(() => member);
</script>

<button type="button" class={phone.btn('primary', true)} aria-label="Merge #{member.number}…" disabled={quick.reading} onclick={quick.start}>Merge…</button>
<PhoneMergeSheet form={quick.form} />
<PhoneSheet title="Merge #{member.number}" bind:open={quick.noting}>
	<p role="status" class="[overflow-wrap:anywhere]">{quick.note}</p>
</PhoneSheet>
