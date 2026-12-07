<script lang="ts">
	// Details for the selected part of an explorable picture (ported from the donor's components/DiagramInspector.tsx).
	import type { Evidence, Exploration } from '../../client/anvil/v1/guide_pb.ts';
	import { btn } from '@anvil/design-system';

	let {
		exploration,
		selected,
		onselect,
		onshowcode,
		compact = false
	}: {
		exploration: Exploration;
		selected: string | null;
		onselect: (id: string | null) => void;
		onshowcode?: (e: Evidence) => void;
		compact?: boolean;
	} = $props();

	const entity = $derived(exploration.entities.find((e) => e.id === selected));
	const relationship = $derived(exploration.relationships.find((r) => r.id === selected));
	const item = $derived(entity ?? relationship);
	const name = (id: string) => exploration.entities.find((e) => e.id === id)?.label ?? id;
	const connections = $derived(entity ? exploration.relationships.filter((r) => r.from === entity.id || r.to === entity.id) : []);
	const caption = 'text-[length:var(--type-caption)] text-muted-foreground';
	const row = 'flex w-full items-baseline justify-between gap-2 rounded-md border border-border/50 px-2 py-1 text-left hover:border-border';
</script>

{#if !item && compact}
	<p class="mt-2 {caption}">Select a component or connection to inspect it.</p>
{:else}
	<aside class="mt-2 flex flex-col gap-2 rounded-md border border-border/50 p-3 text-[13px]" aria-label="Diagram details">
		{#if item}
			<div class="flex items-center justify-between gap-2">
				<h3 class="font-semibold">{item.label}</h3>
				<button type="button" class={btn('ghost')} aria-label="Clear diagram selection" onclick={() => onselect(null)}>×</button>
			</div>
			{#if entity}<span class={caption}>{entity.change === 'changed' ? 'Changed in this review' : 'Existing context'}</span>{/if}
			{#if relationship}<p class={caption}>{name(relationship.from)} → {name(relationship.to)}</p>{/if}
			<p>{item.summary}</p>
			{#if item.evidence}
				{@const evidence = item.evidence}
				<div class="flex items-center gap-2">
					{#if onshowcode}
						<button type="button" class={btn()} onclick={() => onshowcode(evidence)}>Show code</button>
					{:else}
						<span class={caption}>Source reference</span>
					{/if}
					<code class="font-mono text-[11px]">{evidence.filePath}:{evidence.startLine}</code>
				</div>
			{/if}
			{#if connections.length}
				<h4 class="font-medium">Direct connections</h4>
				{#each connections as r (r.id)}
					<button type="button" class={row} aria-label="Inspect connection: {r.label}" onclick={() => onselect(r.id)}>
						<span>{r.label}</span><small class={caption}>{name(r.from)} → {name(r.to)}</small>
					</button>
				{/each}
			{/if}
			{#if relationship}
				<h4 class="font-medium">Components</h4>
				{#each [...new Set([relationship.from, relationship.to])] as id (id)}
					<button type="button" class={row} onclick={() => onselect(id)}>{name(id)}</button>
				{/each}
			{/if}
		{:else}
			<h3 class="font-semibold">Explore the change</h3>
			<p class={caption}>Select a component to see its role, connections, and source.</p>
			{#each exploration.entities as e (e.id)}
				<button type="button" class={row} onclick={() => onselect(e.id)}>
					<span>{e.label}</span><small class={caption}>{e.change === 'changed' ? 'Changed' : 'Context'}</small>
				</button>
			{/each}
		{/if}
	</aside>
{/if}
