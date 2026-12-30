<!-- Lines the reader read in the change that are gone from it, for both layouts: taken back, or deleted then and put back. -->
<script lang="ts">
	import type { TakenBack } from '../../client/anvil/v1/pr_pb.ts';
	import { lines } from './file.svelte.ts';

	let { list, class: size }: { list: TakenBack[]; /** The text's size. */ class: string } = $props();

	const what = (t: TakenBack) =>
		[t.lines.length && `${lines(t.lines.length)} you read here taken back`, t.restored && `${lines(t.restored)} put back`].filter(Boolean).join(', ');
</script>

{#each list as t, i (i)}
	<div class="border-b border-black/40 px-3 py-1.5 text-[#a9b4c2] {size}" data-testid="taken-back">
		<p>Line {t.line}: {what(t)}</p>
		{#if t.lines.length}<pre class="max-h-48 overflow-y-auto font-mono whitespace-pre-wrap text-[color:var(--code-deleted)] [overflow-wrap:anywhere]">{t.lines.join('\n')}</pre>{/if}
	</div>
{/each}
