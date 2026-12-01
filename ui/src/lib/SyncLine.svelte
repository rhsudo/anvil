<script lang="ts">
	import type { QueueSnapshot } from '../client/anvil/v1/queue_pb.ts';
	import { secondary } from '#lib/ui.ts';

	// The queue's sync state and a Refresh button, shared by the queue and the Overview.
	let { snapshot: s, onrefresh }: { snapshot: QueueSnapshot | undefined; onrefresh: () => void } = $props();
</script>

<p data-testid="sync" aria-live="polite" class="flex items-center gap-3 text-[length:var(--type-caption)] text-muted-foreground">
	{#if !s}Connecting…{:else if s.sync?.status === 'checking'}Checking Forgejo…{:else}{s.sync?.message || s.sync?.freshness}{/if}
	<button type="button" class={secondary} onclick={onrefresh}>Refresh</button>
</p>
