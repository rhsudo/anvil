<!-- What the plan council challenged, each with the work session's answer: on the plan's card and in the goal's record. -->
<script lang="ts">
	import LeadText from './LeadText.svelte';

	let { challenges }: { challenges: { id: string; text: string; resolution: string }[] } = $props();
</script>

<ol class="m-0 flex list-none flex-col gap-2 pl-0" aria-label="Challenges">
	{#each challenges as c (c.id)}
		<li class="flex flex-col gap-3 rounded-lg border border-border bg-card px-4 py-3 text-[14px]" data-testid="challenge">
			<LeadText id="{c.id}." text={c.text} />
			<p class="m-0 rounded-r-md border-l-2 bg-background px-3 py-2 text-[13px] leading-[1.6] whitespace-pre-wrap [overflow-wrap:anywhere] {c.resolution ? 'border-[var(--ds-success)]' : 'border-[var(--ds-warning)]'}"><span class="font-medium">Resolution:</span> {c.resolution || 'not resolved yet'}</p>
		</li>
	{/each}
</ol>
