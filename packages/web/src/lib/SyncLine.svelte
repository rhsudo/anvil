<script lang="ts">
	import type { QueueSnapshot } from '../client/anvil/v1/queue_pb.ts';
	import { Button, press } from '@anvil/design-system';

	// The queue's sync state and a Refresh button, shared by the queue and the Overview.
	// `quiet`: an AdapterHint says why there is nothing to sync, so the server's sign-in line isn't repeated.
	let { snapshot: s, onrefresh, quiet = false }: { snapshot: QueueSnapshot | undefined; onrefresh: () => Promise<unknown>; quiet?: boolean } = $props();
</script>

<p data-testid="sync" aria-live="polite" class="flex items-center gap-3 text-[length:var(--type-caption)] text-muted-foreground">
	{#if !s}Connecting…{:else if s.sync?.status === 'checking'}Checking Forgejo…{:else if !quiet}{s.sync?.message || s.sync?.freshness}{/if}
	<Button onclick={press(onrefresh)}>Refresh</Button>
</p>
