<!--
	An agent's long text (a goal's step, a council's challenge), easier to scan: its number, what it says up to the first
	full stop or colon, then the rest, quieter. What is between backticks is drawn as code.
-->
<script lang="ts">
	let { id, text, quiet = false }: { id: string; text: string; /** Done: nothing stands out. */ quiet?: boolean } = $props();

	const parts = $derived(/^((?:`[^`]*`|[^`])*?[.:])\s+(.+)$/s.exec(text)?.slice(1) ?? [text]);
</script>

{#snippet prose(words: string)}{#each words.split('`') as t, k (k)}{#if k % 2}<code class="rounded-sm bg-muted px-1 py-px font-mono text-[12px] [overflow-wrap:anywhere]">{t}</code>{:else}{t}{/if}{/each}{/snippet}

<span class="min-w-0 flex-1 leading-[1.5] [overflow-wrap:anywhere]">
	<span class="block {quiet ? 'text-muted-foreground' : 'font-medium'}"><span class="font-mono text-[12px] font-normal text-muted-foreground">{id}</span> {@render prose(parts[0])}</span>
	{#if parts[1]}<span class="mt-1 block text-[13px] leading-[1.6] whitespace-pre-wrap text-muted-foreground">{@render prose(parts[1])}</span>{/if}
</span>
