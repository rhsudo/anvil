<script lang="ts">
	// The model queue (G8), in the header: what the model is doing and how much waits. Hidden while it is idle.
	import { agent } from './api.ts';

	let running = $state<string[]>([]);
	let waiting = $state<string[]>([]);

	$effect(() => {
		const abort = new AbortController();
		void (async () => {
			while (!abort.signal.aborted) {
				try {
					for await (const q of agent.watchModelQueue({}, { signal: abort.signal })) {
						running = q.running;
						waiting = q.waiting;
					}
				} catch {
					// The server restarted or the stream dropped: try again shortly.
				}
				running = waiting = [];
				await new Promise((r) => setTimeout(r, 3000));
			}
		})();
		return () => abort.abort();
	});
</script>

{#if running.length}
	<span
		class="ml-auto text-[length:var(--type-caption)] text-muted-foreground"
		role="status"
		data-testid="model-queue"
		title={waiting.length ? `Waiting: ${waiting.join(', ')}` : undefined}
	>
		Model: {running.join(', ')}{waiting.length ? ` · ${waiting.length} waiting` : ''}
	</span>
{/if}
