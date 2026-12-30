<!-- What the diff hides and why, each with Show, on the desktop: in the Quiet chip's panel. -->
<script lang="ts">
	import { appearance } from '#lib/diff.svelte.ts';
	import { btn } from '@anvil/design-system';
	import { aboutRow, Hidden, type HiddenOf } from './hidden.svelte.ts';

	let { of }: { of: HiddenOf } = $props();
	const hidden = new Hidden(() => ({ ...of, quiet: appearance.quiet }));
</script>

<div class="flex flex-col gap-1 border-t border-border pt-2" data-testid="hidden-list" aria-busy={hidden.loading}>
	{#if hidden.error}
		<p role="alert" class="text-[var(--ds-danger)]">{hidden.error}</p>
	{:else}
		<p class="font-medium tabular-nums" role="status">{hidden.says || 'Loading…'}</p>
	{/if}
	{#if hidden.rows.length}
		<ul class="max-h-[40vh] overflow-y-auto" aria-label="Hidden changes">
			{#each hidden.rows as r (r.path + r.changes[0].key)}
				<li class="flex items-center gap-2 py-1">
					<span class="min-w-0 flex-1">
						<span class="block truncate" title={r.path}>{r.path}</span>
						<span class="block text-muted-foreground tabular-nums">{aboutRow(r)}</span>
					</span>
					<button type="button" class="{btn('ghost')} flex-none" aria-label="Show {aboutRow(r)} in {r.path}" onclick={() => hidden.show(r)}>Show</button>
				</li>
			{/each}
		</ul>
	{:else if hidden.says}
		<p class="text-muted-foreground">Nothing is hidden.</p>
	{/if}
</div>
