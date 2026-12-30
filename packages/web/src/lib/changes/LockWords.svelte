<!-- What changed in a lock file, on its bar, for both layouts: its packages and what to look at when the server could read
it, else how many lines. -->
<script lang="ts">
	import type { PrFile } from '../../client/anvil/v1/pr_pb.ts';
	import { lines } from './file.svelte.ts';

	let { file }: { file: PrFile } = $props();
</script>

<span class="min-w-0 tabular-nums [overflow-wrap:anywhere]">
	{file.lock?.line ?? `${lines(file.additions + file.deletions)} changed`}
	{#if file.lock?.risks.length}
		<span class="block text-[color:var(--code-modified)]" data-testid="lock-risks">Check: {file.lock.risks.join(' · ')}</span>
	{/if}
</span>
